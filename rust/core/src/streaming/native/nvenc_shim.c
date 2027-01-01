/*
 * C-мост к NVIDIA NVENC (libnvidia-encode.so.1 + libcuda.so.1).
 * Библиотеки драйвера загружаются через dlopen в рантайме; в дистрибутив
 * ProteWine они не входят. Входной кадр NV12 копируется в CUDA-память и
 * передаётся NVENC без программного кодирования.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>

#include <ffnvcodec/nvEncodeAPI.h>

typedef int CUresult;
typedef int CUdevice;
typedef void *CUcontext;
typedef void *CUstream;
typedef uint64_t CUdeviceptr;
#define CUDA_SUCCESS 0
#define CU_MEMORYTYPE_HOST 1
#define CU_MEMORYTYPE_DEVICE 2

typedef struct CUDA_MEMCPY2D {
    size_t srcXInBytes;
    size_t srcY;
    int srcMemoryType;
    const void *srcHost;
    CUdeviceptr srcDevice;
    size_t srcPitch;
    size_t dstXInBytes;
    size_t dstY;
    int dstMemoryType;
    void *dstHost;
    CUdeviceptr dstDevice;
    size_t dstPitch;
    size_t WidthInBytes;
    size_t Height;
} CUDA_MEMCPY2D;

typedef CUresult (*cuInitFn)(unsigned int);
typedef CUresult (*cuDeviceGetFn)(CUdevice *, int);
typedef CUresult (*cuDevicePrimaryCtxRetainFn)(CUcontext *, CUdevice);
typedef CUresult (*cuCtxSetCurrentFn)(CUcontext);
typedef CUresult (*cuCtxGetCurrentFn)(CUcontext *);
typedef CUresult (*cuMemAllocFn)(CUdeviceptr *, size_t);
typedef CUresult (*cuMemFreeFn)(CUdeviceptr);
typedef CUresult (*cuMemcpy2DFn)(const CUDA_MEMCPY2D *);
typedef CUresult (*cuMemcpyHtoDFn)(CUdeviceptr, const void *, size_t);
typedef CUresult (*cuMemcpyDtoHFn)(void *, CUdeviceptr, size_t);

typedef struct CudaApi {
    void *lib;
    cuInitFn init;
    cuDeviceGetFn device_get;
    cuDevicePrimaryCtxRetainFn primary_retain;
    cuCtxSetCurrentFn ctx_set_current;
    cuCtxGetCurrentFn ctx_get_current;
    cuMemAllocFn mem_alloc;
    cuMemFreeFn mem_free;
    cuMemcpy2DFn memcpy2d;
    cuMemcpyHtoDFn memcpy_htod;
    cuMemcpyDtoHFn memcpy_dtoh;
} CudaApi;

typedef NVENCSTATUS (NVENCAPI *NvEncodeAPICreateInstanceFn)(NV_ENCODE_API_FUNCTION_LIST *);
typedef NVENCSTATUS (NVENCAPI *NvEncodeAPIGetMaxSupportedVersionFn)(uint32_t *);

typedef struct NvEncApi {
    void *lib;
    NV_ENCODE_API_FUNCTION_LIST f;
    int loaded;
    char error[256];
} NvEncApi;

static CudaApi g_cuda;
static int g_cuda_load = 0;
static CUcontext g_cuda_ctx = NULL;
static pthread_mutex_t g_cuda_mutex = PTHREAD_MUTEX_INITIALIZER;
static NvEncApi g_nvenc;
static pthread_mutex_t g_nvenc_mutex = PTHREAD_MUTEX_INITIALIZER;

static void copy_error(char *dst, size_t len, const char *text) {
    if (!dst || len == 0) return;
    snprintf(dst, len, "%s", text ? text : "");
}

static int cuda_load(char *err, size_t err_len) {
    pthread_mutex_lock(&g_cuda_mutex);
    if (g_cuda_load == 2 && g_cuda.lib) {
        pthread_mutex_unlock(&g_cuda_mutex);
        return 0;
    }
    if (g_cuda_load == 3) {
        pthread_mutex_unlock(&g_cuda_mutex);
        copy_error(err, err_len, "libcuda.so.1 unavailable");
        return -1;
    }
    g_cuda_load = 1;
    memset(&g_cuda, 0, sizeof(g_cuda));
    g_cuda.lib = dlopen("libcuda.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!g_cuda.lib) g_cuda.lib = dlopen("libcuda.so", RTLD_NOW | RTLD_LOCAL);
    if (!g_cuda.lib) {
        g_cuda_load = 3;
        pthread_mutex_unlock(&g_cuda_mutex);
        copy_error(err, err_len, "libcuda.so.1 not found: install NVIDIA driver");
        return -1;
    }
#define CUDA_SYM(field, name) \
    do { *(void **)(&g_cuda.field) = dlsym(g_cuda.lib, name); \
        if (!g_cuda.field) { \
            g_cuda_load = 3; \
            pthread_mutex_unlock(&g_cuda_mutex); \
            copy_error(err, err_len, "libcuda: symbol " name " not found"); \
            return -1; \
        } \
    } while (0)
    CUDA_SYM(init, "cuInit");
    CUDA_SYM(device_get, "cuDeviceGet");
    CUDA_SYM(primary_retain, "cuDevicePrimaryCtxRetain");
    CUDA_SYM(ctx_set_current, "cuCtxSetCurrent");
    CUDA_SYM(ctx_get_current, "cuCtxGetCurrent");
    CUDA_SYM(mem_alloc, "cuMemAlloc_v2");
    CUDA_SYM(mem_free, "cuMemFree_v2");
    CUDA_SYM(memcpy2d, "cuMemcpy2D_v2");
    CUDA_SYM(memcpy_htod, "cuMemcpyHtoD_v2");
    CUDA_SYM(memcpy_dtoh, "cuMemcpyDtoH_v2");
#undef CUDA_SYM
    CUresult res = g_cuda.init(0);
    if (res != CUDA_SUCCESS) {
        g_cuda_load = 3;
        pthread_mutex_unlock(&g_cuda_mutex);
        snprintf(err, err_len, "cuInit: error %d", res);
        return -1;
    }
    CUdevice dev = 0;
    res = g_cuda.device_get(&dev, 0);
    if (res != CUDA_SUCCESS) {
        g_cuda_load = 3;
        pthread_mutex_unlock(&g_cuda_mutex);
        snprintf(err, err_len, "cuDeviceGet: error %d", res);
        return -1;
    }
    CUcontext ctx = NULL;
    res = g_cuda.primary_retain(&ctx, dev);
    if (res != CUDA_SUCCESS || !ctx) {
        g_cuda_load = 3;
        pthread_mutex_unlock(&g_cuda_mutex);
        snprintf(err, err_len, "cuDevicePrimaryCtxRetain: error %d", res);
        return -1;
    }
    g_cuda_ctx = ctx;
    g_cuda_load = 2;
    pthread_mutex_unlock(&g_cuda_mutex);
    return 0;
}

static int cuda_current(char *err, size_t err_len) {
    if (cuda_load(err, err_len) != 0) return -1;
    pthread_mutex_lock(&g_cuda_mutex);
    CUcontext current = NULL;
    g_cuda.ctx_get_current(&current);
    if (current != g_cuda_ctx) {
        CUresult res = g_cuda.ctx_set_current(g_cuda_ctx);
        if (res != CUDA_SUCCESS) {
            pthread_mutex_unlock(&g_cuda_mutex);
            snprintf(err, err_len, "cuCtxSetCurrent: error %d", res);
            return -1;
        }
    }
    pthread_mutex_unlock(&g_cuda_mutex);
    return 0;
}

static int nvenc_load(char *err, size_t err_len) {
    pthread_mutex_lock(&g_nvenc_mutex);
    if (g_nvenc.loaded == 2) {
        pthread_mutex_unlock(&g_nvenc_mutex);
        return 0;
    }
    if (g_nvenc.loaded == 3) {
        copy_error(err, err_len, g_nvenc.error[0] ? g_nvenc.error : "NVENC unavailable");
        pthread_mutex_unlock(&g_nvenc_mutex);
        return -1;
    }
    g_nvenc.loaded = 1;
    g_nvenc.lib = dlopen("libnvidia-encode.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!g_nvenc.lib) g_nvenc.lib = dlopen("libnvidia-encode.so", RTLD_NOW | RTLD_LOCAL);
    if (!g_nvenc.lib) {
        snprintf(g_nvenc.error, sizeof(g_nvenc.error), "libnvidia-encode.so.1 not found: install NVIDIA driver");
        g_nvenc.loaded = 3;
        copy_error(err, err_len, g_nvenc.error);
        pthread_mutex_unlock(&g_nvenc_mutex);
        return -1;
    }
    NvEncodeAPIGetMaxSupportedVersionFn max_ver_fn =
        (NvEncodeAPIGetMaxSupportedVersionFn)dlsym(g_nvenc.lib, "NvEncodeAPIGetMaxSupportedVersion");
    NvEncodeAPICreateInstanceFn create_fn =
        (NvEncodeAPICreateInstanceFn)dlsym(g_nvenc.lib, "NvEncodeAPICreateInstance");
    if (!max_ver_fn || !create_fn) {
        snprintf(g_nvenc.error, sizeof(g_nvenc.error), "libnvidia-encode: NVENC API symbols missing");
        g_nvenc.loaded = 3;
        copy_error(err, err_len, g_nvenc.error);
        pthread_mutex_unlock(&g_nvenc_mutex);
        return -1;
    }
    uint32_t max_ver = 0;
    if (max_ver_fn(&max_ver) != NV_ENC_SUCCESS) {
        snprintf(g_nvenc.error, sizeof(g_nvenc.error), "NvEncodeAPIGetMaxSupportedVersion failed");
        g_nvenc.loaded = 3;
        copy_error(err, err_len, g_nvenc.error);
        pthread_mutex_unlock(&g_nvenc_mutex);
        return -1;
    }
    uint32_t driver_major = max_ver >> 4;
    uint32_t driver_minor = max_ver & 0xf;
    if (driver_major < NVENCAPI_MAJOR_VERSION || (driver_major == NVENCAPI_MAJOR_VERSION && driver_minor < NVENCAPI_MINOR_VERSION)) {
        snprintf(g_nvenc.error, sizeof(g_nvenc.error),
                 "NVIDIA driver supports NVENC API %u.%u, %d.%d required",
                 driver_major, driver_minor, NVENCAPI_MAJOR_VERSION, NVENCAPI_MINOR_VERSION);
        g_nvenc.loaded = 3;
        copy_error(err, err_len, g_nvenc.error);
        pthread_mutex_unlock(&g_nvenc_mutex);
        return -1;
    }
    memset(&g_nvenc.f, 0, sizeof(g_nvenc.f));
    g_nvenc.f.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    NVENCSTATUS st = create_fn(&g_nvenc.f);
    if (st != NV_ENC_SUCCESS) {
        snprintf(g_nvenc.error, sizeof(g_nvenc.error), "NvEncodeAPICreateInstance: NVENCSTATUS %d", (int)st);
        g_nvenc.loaded = 3;
        copy_error(err, err_len, g_nvenc.error);
        pthread_mutex_unlock(&g_nvenc_mutex);
        return -1;
    }
    g_nvenc.loaded = 2;
    pthread_mutex_unlock(&g_nvenc_mutex);
    return 0;
}

static const char *nv_status_text(NVENCSTATUS st) {
    switch (st) {
    case NV_ENC_SUCCESS: return "success";
    case NV_ENC_ERR_NO_ENCODE_DEVICE: return "no encoding device";
    case NV_ENC_ERR_UNSUPPORTED_DEVICE: return "unsupported device";
    case NV_ENC_ERR_INVALID_ENCODERDEVICE: return "invalid encoder device";
    case NV_ENC_ERR_INVALID_DEVICE: return "invalid CUDA context";
    case NV_ENC_ERR_DEVICE_NOT_EXIST: return "device does not exist";
    case NV_ENC_ERR_INVALID_PTR: return "invalid pointer";
    case NV_ENC_ERR_INVALID_PARAM: return "invalid parameter";
    case NV_ENC_ERR_INVALID_CALL: return "invalid call";
    case NV_ENC_ERR_OUT_OF_MEMORY: return "out of memory";
    case NV_ENC_ERR_ENCODER_NOT_INITIALIZED: return "encoder not initialized";
    case NV_ENC_ERR_UNSUPPORTED_PARAM: return "unsupported parameter";
    case NV_ENC_ERR_LOCK_BUSY: return "buffer busy";
    case NV_ENC_ERR_NOT_ENOUGH_BUFFER: return "buffer too small";
    case NV_ENC_ERR_INVALID_VERSION: return "NVENC API version not supported by driver";
    case NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY: return "too many NVENC sessions";
    case NV_ENC_ERR_RESOURCE_REGISTER_FAILED: return "resource registration failed";
    case NV_ENC_ERR_NEED_MORE_OUTPUT: return "larger buffer required";
    default: return "NVENC error";
    }
}

static void nv_error(const char *what, NVENCSTATUS st, void *session, char *err, size_t err_len) {
    if (session && g_nvenc.f.nvEncGetLastErrorString) {
        const char *detail = g_nvenc.f.nvEncGetLastErrorString(session);
        snprintf(err, err_len, "%s: %s (%d)%s%s", what, nv_status_text(st), (int)st,
                 detail && *detail ? ": " : "", detail ? detail : "");
    } else {
        snprintf(err, err_len, "%s: %s (%d)", what, nv_status_text(st), (int)st);
    }
}

int pws_nvenc_capabilities(int *h264_enc, char *err, size_t err_len) {
    if (h264_enc) *h264_enc = 0;
    if (cuda_load(err, err_len) != 0) return -1;
    if (nvenc_load(err, err_len) != 0) return -1;
    if (cuda_current(err, err_len) != 0) return -1;
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS session_params;
    memset(&session_params, 0, sizeof(session_params));
    session_params.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    session_params.apiVersion = NVENCAPI_VERSION;
    session_params.device = g_cuda_ctx;
    session_params.deviceType = NV_ENC_DEVICE_TYPE_CUDA;
    void *session = NULL;
    NVENCSTATUS st = g_nvenc.f.nvEncOpenEncodeSessionEx(&session_params, &session);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncOpenEncodeSessionEx", st, NULL, err, err_len);
        return -1;
    }
    GUID guids[32];
    uint32_t count = 32;
    st = g_nvenc.f.nvEncGetEncodeGUIDs(session, guids, sizeof(guids) / sizeof(guids[0]), &count);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncGetEncodeGUIDs", st, session, err, err_len);
        g_nvenc.f.nvEncDestroyEncoder(session);
        return -1;
    }
    for (uint32_t i = 0; i < count; i++) {
        if (memcmp(&guids[i], &NV_ENC_CODEC_H264_GUID, sizeof(GUID)) == 0) {
            if (h264_enc) *h264_enc = 1;
            break;
        }
    }
    g_nvenc.f.nvEncDestroyEncoder(session);
    return 0;
}

typedef struct PwsNvEnc {
    void *session;
    uint32_t width, height, fps;
    uint32_t pitch;
    uint32_t bitrate_bps;
    uint32_t intra_period;
    uint64_t frame_count;
    int force_keyframe;
    CUdeviceptr input_device;
    NV_ENC_REGISTERED_PTR registered;
    NV_ENC_BUFFER_FORMAT mapped_fmt;
    void *bitstream;
    NV_ENC_CONFIG config;
    NV_ENC_INITIALIZE_PARAMS params;
} PwsNvEnc;

int pws_nvenc_create(uint32_t width, uint32_t height, uint32_t fps, uint32_t bitrate_bps,
                     uint32_t intra_period, PwsNvEnc **out, char *err, size_t err_len) {
    if (!out) return -1;
    *out = NULL;
    if (width < 16 || height < 16 || fps == 0) {
        copy_error(err, err_len, "invalid NVENC parameters");
        return -1;
    }
    if (cuda_load(err, err_len) != 0) return -1;
    if (nvenc_load(err, err_len) != 0) return -1;
    if (cuda_current(err, err_len) != 0) return -1;

    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS session_params;
    memset(&session_params, 0, sizeof(session_params));
    session_params.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    session_params.apiVersion = NVENCAPI_VERSION;
    session_params.device = g_cuda_ctx;
    session_params.deviceType = NV_ENC_DEVICE_TYPE_CUDA;
    void *session = NULL;
    NVENCSTATUS st = g_nvenc.f.nvEncOpenEncodeSessionEx(&session_params, &session);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncOpenEncodeSessionEx", st, NULL, err, err_len);
        return -1;
    }

    PwsNvEnc *enc = calloc(1, sizeof(*enc));
    if (!enc) {
        copy_error(err, err_len, "out of memory");
        g_nvenc.f.nvEncDestroyEncoder(session);
        return -1;
    }
    enc->session = session;
    enc->width = width;
    enc->height = height;
    enc->fps = fps;
    enc->bitrate_bps = bitrate_bps;
    enc->intra_period = intra_period ? intra_period : fps * 2;
    enc->pitch = (width + 3u) & ~3u;

    NV_ENC_PRESET_CONFIG preset;
    memset(&preset, 0, sizeof(preset));
    preset.version = NV_ENC_PRESET_CONFIG_VER;
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    NV_ENC_TUNING_INFO tuning = NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
    st = g_nvenc.f.nvEncGetEncodePresetConfigEx(session, NV_ENC_CODEC_H264_GUID,
                                                NV_ENC_PRESET_P2_GUID, tuning, &preset);
    if (st != NV_ENC_SUCCESS) {
        tuning = NV_ENC_TUNING_INFO_LOW_LATENCY;
        st = g_nvenc.f.nvEncGetEncodePresetConfigEx(session, NV_ENC_CODEC_H264_GUID,
                                                    NV_ENC_PRESET_P2_GUID, tuning, &preset);
        if (st != NV_ENC_SUCCESS) {
            nv_error("nvEncGetEncodePresetConfigEx", st, session, err, err_len);
            goto fail;
        }
    }
    enc->config = preset.presetCfg;
    NV_ENC_CONFIG *config = &enc->config;
    config->version = NV_ENC_CONFIG_VER;
    config->profileGUID = NV_ENC_H264_PROFILE_HIGH_GUID;
    config->gopLength = enc->intra_period;
    config->frameIntervalP = 1; /* B-frames = 0 */
    config->rcParams.rateControlMode = NV_ENC_PARAMS_RC_CBR;
    config->rcParams.averageBitRate = bitrate_bps;
    config->rcParams.maxBitRate = bitrate_bps;
    config->rcParams.vbvBufferSize = bitrate_bps > 200000 ? bitrate_bps / 2 : bitrate_bps;
    config->rcParams.vbvInitialDelay = 0;
    config->rcParams.enableLookahead = 0;
    config->rcParams.lookaheadDepth = 0;
    config->rcParams.disableIadapt = 1;
    config->rcParams.disableBadapt = 1;
    config->rcParams.multiPass = NV_ENC_MULTI_PASS_DISABLED;
    config->rcParams.qpMapMode = NV_ENC_QP_MAP_DISABLED;
    config->rcParams.zeroReorderDelay = 1;

    NV_ENC_CONFIG_H264 *h264 = &config->encodeCodecConfig.h264Config;
    memset(&h264->h264VUIParameters, 0, sizeof(h264->h264VUIParameters));
    h264->repeatSPSPPS = 1;
    h264->disableSPSPPS = 0;
    h264->outputAUD = 1;
    h264->idrPeriod = enc->intra_period;
    h264->sliceMode = 3;
    h264->sliceModeData = 1;
    h264->enableFillerDataInsertion = 0;
    h264->outputBufferingPeriodSEI = 0;
    h264->outputPictureTimingSEI = 0;
    h264->useBFramesAsRef = NV_ENC_BFRAME_REF_MODE_DISABLED;
    h264->maxNumRefFrames = 1;
    h264->h264VUIParameters.videoSignalTypePresentFlag = 1;
    h264->h264VUIParameters.videoFullRangeFlag = 0;
    h264->h264VUIParameters.colourDescriptionPresentFlag = 1;
    h264->h264VUIParameters.colourPrimaries = 1;
    h264->h264VUIParameters.transferCharacteristics = 1;
    h264->h264VUIParameters.colourMatrix = 1;

    NV_ENC_INITIALIZE_PARAMS *ip = &enc->params;
    memset(ip, 0, sizeof(*ip));
    ip->version = NV_ENC_INITIALIZE_PARAMS_VER;
    ip->encodeGUID = NV_ENC_CODEC_H264_GUID;
    ip->presetGUID = NV_ENC_PRESET_P2_GUID;
    ip->encodeWidth = width;
    ip->encodeHeight = height;
    ip->darWidth = width;
    ip->darHeight = height;
    ip->frameRateNum = fps;
    ip->frameRateDen = 1;
    ip->enableEncodeAsync = 0;
    ip->enablePTD = 1;
    ip->encodeConfig = &enc->config;
    ip->maxEncodeWidth = width;
    ip->maxEncodeHeight = height;
    ip->tuningInfo = tuning;
    ip->bufferFormat = NV_ENC_BUFFER_FORMAT_NV12;

    st = g_nvenc.f.nvEncInitializeEncoder(session, ip);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncInitializeEncoder", st, session, err, err_len);
        goto fail;
    }

    size_t buffer_size = (size_t)enc->pitch * height + (size_t)enc->pitch * ((height + 1) / 2);
    CUresult cu = g_cuda.mem_alloc(&enc->input_device, buffer_size);
    if (cu != CUDA_SUCCESS || !enc->input_device) {
        snprintf(err, err_len, "cuMemAlloc(%zu): error %d", buffer_size, cu);
        goto fail;
    }

    NV_ENC_REGISTER_RESOURCE reg;
    memset(&reg, 0, sizeof(reg));
    reg.version = NV_ENC_REGISTER_RESOURCE_VER;
    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR;
    reg.width = width;
    reg.height = height;
    reg.pitch = enc->pitch;
    reg.resourceToRegister = (void *)(uintptr_t)enc->input_device;
    reg.bufferFormat = NV_ENC_BUFFER_FORMAT_NV12;
    reg.bufferUsage = NV_ENC_INPUT_IMAGE;
    st = g_nvenc.f.nvEncRegisterResource(session, &reg);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncRegisterResource", st, session, err, err_len);
        goto fail;
    }
    enc->registered = reg.registeredResource;

    NV_ENC_CREATE_BITSTREAM_BUFFER alloc;
    memset(&alloc, 0, sizeof(alloc));
    alloc.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
    alloc.size = (uint32_t)((size_t)width * height * 3 / 2 + 131072);
    st = g_nvenc.f.nvEncCreateBitstreamBuffer(session, &alloc);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncCreateBitstreamBuffer", st, session, err, err_len);
        goto fail;
    }
    enc->bitstream = alloc.bitstreamBuffer;
    *out = enc;
    return 0;

fail:
    if (enc->bitstream) g_nvenc.f.nvEncDestroyBitstreamBuffer(session, enc->bitstream);
    if (enc->registered) g_nvenc.f.nvEncUnregisterResource(session, enc->registered);
    if (enc->input_device) g_cuda.mem_free(enc->input_device);
    g_nvenc.f.nvEncDestroyEncoder(session);
    free(enc);
    return -1;
}

void pws_nvenc_destroy(PwsNvEnc *enc) {
    if (!enc) return;
    char err[128];
    cuda_current(err, sizeof(err));
    if (enc->bitstream) g_nvenc.f.nvEncDestroyBitstreamBuffer(enc->session, enc->bitstream);
    if (enc->registered) g_nvenc.f.nvEncUnregisterResource(enc->session, enc->registered);
    if (enc->input_device) g_cuda.mem_free(enc->input_device);
    if (enc->session) g_nvenc.f.nvEncDestroyEncoder(enc->session);
    free(enc);
}

void pws_nvenc_set_bitrate(PwsNvEnc *enc, uint32_t bitrate_bps) {
    if (!enc || bitrate_bps == 0) return;
    enc->bitrate_bps = bitrate_bps;
}

void pws_nvenc_request_keyframe(PwsNvEnc *enc) {
    if (enc) enc->force_keyframe = 1;
}

static int nvenc_reconfigure(PwsNvEnc *enc, char *err, size_t err_len) {
    NV_ENC_RECONFIGURE_PARAMS rp;
    memset(&rp, 0, sizeof(rp));
    rp.version = NV_ENC_RECONFIGURE_PARAMS_VER;
    rp.reInitEncodeParams = enc->params;
    rp.reInitEncodeParams.encodeConfig = &enc->config;
    rp.reInitEncodeParams.version = NV_ENC_INITIALIZE_PARAMS_VER;
    rp.resetEncoder = 0;
    rp.forceIDR = 0;
    enc->config.rcParams.averageBitRate = enc->bitrate_bps;
    enc->config.rcParams.maxBitRate = enc->bitrate_bps;
    enc->config.rcParams.vbvBufferSize = enc->bitrate_bps > 200000 ? enc->bitrate_bps / 2 : enc->bitrate_bps;
    NVENCSTATUS st = g_nvenc.f.nvEncReconfigureEncoder(enc->session, &rp);
    if (st != NV_ENC_SUCCESS) {
        rp.resetEncoder = 1;
        st = g_nvenc.f.nvEncReconfigureEncoder(enc->session, &rp);
        if (st != NV_ENC_SUCCESS) {
            nv_error("nvEncReconfigureEncoder", st, enc->session, err, err_len);
            return -1;
        }
    }
    return 0;
}

int pws_nvenc_encode(PwsNvEnc *enc, const uint8_t *nv12, size_t nv12_size,
                     uint8_t **out_data, size_t *out_size, int *out_keyframe,
                     uint32_t *out_width, uint32_t *out_height,
                     char *err, size_t err_len) {
    if (!enc || !out_data || !out_size) {
        copy_error(err, err_len, "invalid NVENC encode arguments");
        return -1;
    }
    *out_data = NULL;
    *out_size = 0;
    if (cuda_current(err, err_len) != 0) return -1;
    uint32_t pitch = enc->pitch;
    size_t expected = (size_t)enc->width * enc->height +
                      (size_t)enc->width * ((enc->height + 1) / 2);
    if (nv12_size < expected) {
        snprintf(err, err_len, "NVENC NV12 buffer too short (%zu < %zu)", nv12_size, expected);
        return -1;
    }
    if (enc->bitrate_bps && enc->bitrate_bps != enc->config.rcParams.averageBitRate) {
        if (nvenc_reconfigure(enc, err, err_len) != 0) return -1;
    }
    /* Копируем Y и UV плоскости в CUDA-память с учётом pitch. */
    for (uint32_t plane = 0; plane < 2; plane++) {
        CUDA_MEMCPY2D copy;
        memset(&copy, 0, sizeof(copy));
        size_t src_offset = plane == 0 ? 0 : (size_t)enc->width * enc->height;
        size_t dst_offset = plane == 0 ? 0 : (size_t)pitch * enc->height;
        copy.srcMemoryType = CU_MEMORYTYPE_HOST;
        copy.srcHost = nv12 + src_offset;
        copy.srcPitch = enc->width;
        copy.dstMemoryType = CU_MEMORYTYPE_DEVICE;
        copy.dstDevice = enc->input_device + dst_offset;
        copy.dstPitch = pitch;
        copy.WidthInBytes = enc->width;
        copy.Height = plane == 0 ? enc->height : (enc->height + 1) / 2;
        CUresult cu = g_cuda.memcpy2d(&copy);
        if (cu != CUDA_SUCCESS) {
            snprintf(err, err_len, "cuMemcpy2D(NVENC plane %u): error %d", plane, cu);
            return -1;
        }
    }

    NV_ENC_MAP_INPUT_RESOURCE map;
    memset(&map, 0, sizeof(map));
    map.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    map.registeredResource = enc->registered;
    NVENCSTATUS st = g_nvenc.f.nvEncMapInputResource(enc->session, &map);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncMapInputResource", st, enc->session, err, err_len);
        return -1;
    }

    int keyframe = (enc->frame_count == 0) || enc->force_keyframe ||
                   (enc->intra_period > 0 && (enc->frame_count % enc->intra_period) == 0);
    enc->force_keyframe = 0;

    NV_ENC_PIC_PARAMS pic;
    memset(&pic, 0, sizeof(pic));
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.inputWidth = enc->width;
    pic.inputHeight = enc->height;
    pic.inputPitch = pitch;
    pic.inputBuffer = map.mappedResource;
    pic.bufferFmt = map.mappedBufferFmt;
    pic.outputBitstream = enc->bitstream;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    pic.encodePicFlags = keyframe ? NV_ENC_PIC_FLAG_FORCEIDR : 0;
    pic.inputTimeStamp = enc->frame_count;
    pic.frameIdx = (uint32_t)enc->frame_count;
    st = g_nvenc.f.nvEncEncodePicture(enc->session, &pic);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncEncodePicture", st, enc->session, err, err_len);
        g_nvenc.f.nvEncUnmapInputResource(enc->session, map.mappedResource);
        return -1;
    }

    NV_ENC_LOCK_BITSTREAM lock;
    memset(&lock, 0, sizeof(lock));
    lock.version = NV_ENC_LOCK_BITSTREAM_VER;
    lock.outputBitstream = enc->bitstream;
    lock.doNotWait = 0;
    st = g_nvenc.f.nvEncLockBitstream(enc->session, &lock);
    if (st != NV_ENC_SUCCESS) {
        nv_error("nvEncLockBitstream", st, enc->session, err, err_len);
        g_nvenc.f.nvEncUnmapInputResource(enc->session, map.mappedResource);
        return -1;
    }
    size_t size = lock.bitstreamSizeInBytes;
    uint8_t *data = malloc(size ? size : 1);
    if (!data) {
        g_nvenc.f.nvEncUnlockBitstream(enc->session, enc->bitstream);
        g_nvenc.f.nvEncUnmapInputResource(enc->session, map.mappedResource);
        copy_error(err, err_len, "out of memory for encoded NVENC frame");
        return -1;
    }
    if (size) memcpy(data, lock.bitstreamBufferPtr, size);
    int is_idr = lock.pictureType == NV_ENC_PIC_TYPE_IDR;
    if (out_keyframe) *out_keyframe = keyframe || is_idr;
    if (out_width) *out_width = enc->width;
    if (out_height) *out_height = enc->height;
    g_nvenc.f.nvEncUnlockBitstream(enc->session, enc->bitstream);
    g_nvenc.f.nvEncUnmapInputResource(enc->session, map.mappedResource);

    enc->frame_count++;
    *out_data = data;
    *out_size = size;
    return 0;
}
