/*
 * C-мост к NVIDIA NVDEC (libnvcuvid.so.1 + libcuda.so.1).
 * Библиотеки драйвера загружаются через dlopen в рантайме; в дистрибутив
 * ProteWine они не входят. Парсер H.264 от NVDEC разбирает Annex-B поток,
 * аппаратный декодер выдаёт NV12; кадр копируется в буфер декодера.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>

#include <ffnvcodec/dynlink_cuda.h>
#include <ffnvcodec/dynlink_nvcuvid.h>

#define PWS_NVDEC_MAX_SURFACES 32

typedef int (*cuInitFn)(unsigned int);
typedef int (*cuDeviceGetFn)(CUdevice *, int);
typedef int (*cuDevicePrimaryCtxRetainFn)(CUcontext *, CUdevice);
typedef int (*cuCtxSetCurrentFn)(CUcontext);
typedef int (*cuCtxGetCurrentFn)(CUcontext *);
typedef int (*cuMemcpyDtoHFn)(void *, CUdeviceptr, size_t);

typedef struct NvdecCudaApi {
    void *lib;
    cuInitFn init;
    cuDeviceGetFn device_get;
    cuDevicePrimaryCtxRetainFn primary_retain;
    cuCtxSetCurrentFn ctx_set_current;
    cuCtxGetCurrentFn ctx_get_current;
    cuMemcpyDtoHFn memcpy_dtoh;
} NvdecCudaApi;

typedef struct NvdecApi {
    void *lib;
    int loaded;
    char error[256];
    tcuvidCreateVideoParser *create_parser;
    tcuvidParseVideoData *parse_video_data;
    tcuvidDestroyVideoParser *destroy_parser;
    tcuvidCreateDecoder *create_decoder;
    tcuvidDestroyDecoder *destroy_decoder;
    tcuvidDecodePicture *decode_picture;
    tcuvidMapVideoFrame64 *map_video_frame;
    tcuvidUnmapVideoFrame64 *unmap_video_frame;
    tcuvidGetDecoderCaps *get_decoder_caps;
} NvdecApi;

typedef struct PwsNvDec {
    CUvideoparser parser;
    CUvideodecoder coder;
    pthread_mutex_t mutex;
    /* Параметры текущей последовательности (sequence callback). */
    uint32_t coded_width;
    uint32_t coded_height;
    uint32_t display_width;
    uint32_t display_height;
    uint32_t target_width;
    uint32_t target_height;
    uint32_t num_surfaces;
    /* Выходной NV12-буфер, принадлежит декодеру. */
    uint8_t *frame_buf;
    size_t frame_cap;
    uint32_t out_width;
    uint32_t out_height;
    uint32_t out_stride;
    uint32_t out_chroma_offset;
    int have_frame;
    int sequence_changed;
    int failed;
    uint64_t frame_pts;
    char last_error[256];
} PwsNvDec;

typedef struct PwsNvDecoded {
    const uint8_t *data;
    uint32_t width;
    uint32_t height;
    uint32_t stride;
    uint32_t chroma_offset;
    uint64_t pts;
} PwsNvDecoded;

static NvdecCudaApi g_cuda;
static int g_cuda_load = 0;
static CUcontext g_cuda_ctx = NULL;
static pthread_mutex_t g_cuda_mutex = PTHREAD_MUTEX_INITIALIZER;
static NvdecApi g_nvdec;
static pthread_mutex_t g_nvdec_mutex = PTHREAD_MUTEX_INITIALIZER;

static void copy_error(char *dst, size_t len, const char *text) {
    if (!dst || len == 0) return;
    snprintf(dst, len, "%s", text ? text : "");
}

static int nvdec_cuda_load(char *err, size_t err_len) {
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
    CUDA_SYM(memcpy_dtoh, "cuMemcpyDtoH_v2");
#undef CUDA_SYM
    int res = g_cuda.init(0);
    if (res != 0) {
        g_cuda_load = 3;
        pthread_mutex_unlock(&g_cuda_mutex);
        snprintf(err, err_len, "cuInit: error %d", res);
        return -1;
    }
    CUdevice dev = 0;
    res = g_cuda.device_get(&dev, 0);
    if (res != 0) {
        g_cuda_load = 3;
        pthread_mutex_unlock(&g_cuda_mutex);
        snprintf(err, err_len, "cuDeviceGet: error %d", res);
        return -1;
    }
    CUcontext ctx = NULL;
    res = g_cuda.primary_retain(&ctx, dev);
    if (res != 0 || !ctx) {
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

static int nvdec_cuda_current(char *err, size_t err_len) {
    if (nvdec_cuda_load(err, err_len) != 0) return -1;
    CUcontext current = NULL;
    pthread_mutex_lock(&g_cuda_mutex);
    g_cuda.ctx_get_current(&current);
    if (current != g_cuda_ctx) {
        int res = g_cuda.ctx_set_current(g_cuda_ctx);
        if (res != 0) {
            pthread_mutex_unlock(&g_cuda_mutex);
            snprintf(err, err_len, "cuCtxSetCurrent: error %d", res);
            return -1;
        }
    }
    pthread_mutex_unlock(&g_cuda_mutex);
    return 0;
}

static int nvdec_load(char *err, size_t err_len) {
    pthread_mutex_lock(&g_nvdec_mutex);
    if (g_nvdec.loaded == 2) {
        pthread_mutex_unlock(&g_nvdec_mutex);
        return 0;
    }
    if (g_nvdec.loaded == 3) {
        copy_error(err, err_len, g_nvdec.error[0] ? g_nvdec.error : "NVDEC unavailable");
        pthread_mutex_unlock(&g_nvdec_mutex);
        return -1;
    }
    g_nvdec.loaded = 1;
    g_nvdec.lib = dlopen("libnvcuvid.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!g_nvdec.lib) g_nvdec.lib = dlopen("libnvcuvid.so", RTLD_NOW | RTLD_LOCAL);
    if (!g_nvdec.lib) {
        snprintf(g_nvdec.error, sizeof(g_nvdec.error),
                 "libnvcuvid.so.1 not found: install NVIDIA driver");
        g_nvdec.loaded = 3;
        copy_error(err, err_len, g_nvdec.error);
        pthread_mutex_unlock(&g_nvdec_mutex);
        return -1;
    }
#define NVDEC_SYM_REQ(field, name) \
    do { *(void **)(&g_nvdec.field) = dlsym(g_nvdec.lib, name); \
        if (!g_nvdec.field) { \
            snprintf(g_nvdec.error, sizeof(g_nvdec.error), "libnvcuvid: symbol " name " not found"); \
            g_nvdec.loaded = 3; \
            copy_error(err, err_len, g_nvdec.error); \
            pthread_mutex_unlock(&g_nvdec_mutex); \
            return -1; \
        } \
    } while (0)
    NVDEC_SYM_REQ(create_parser, "cuvidCreateVideoParser");
    NVDEC_SYM_REQ(parse_video_data, "cuvidParseVideoData");
    NVDEC_SYM_REQ(destroy_parser, "cuvidDestroyVideoParser");
    NVDEC_SYM_REQ(create_decoder, "cuvidCreateDecoder");
    NVDEC_SYM_REQ(destroy_decoder, "cuvidDestroyDecoder");
    NVDEC_SYM_REQ(decode_picture, "cuvidDecodePicture");
#undef NVDEC_SYM_REQ
    *(void **)(&g_nvdec.map_video_frame) = dlsym(g_nvdec.lib, "cuvidMapVideoFrame64");
    *(void **)(&g_nvdec.unmap_video_frame) = dlsym(g_nvdec.lib, "cuvidUnmapVideoFrame64");
    if (!g_nvdec.map_video_frame || !g_nvdec.unmap_video_frame) {
        /* Старые драйверы без 64-битной версии: сигнатуры совпадают на x86_64. */
        *(void **)(&g_nvdec.map_video_frame) = dlsym(g_nvdec.lib, "cuvidMapVideoFrame");
        *(void **)(&g_nvdec.unmap_video_frame) = dlsym(g_nvdec.lib, "cuvidUnmapVideoFrame");
    }
    if (!g_nvdec.map_video_frame || !g_nvdec.unmap_video_frame) {
        snprintf(g_nvdec.error, sizeof(g_nvdec.error),
                 "libnvcuvid: symbol cuvidMapVideoFrame not found");
        g_nvdec.loaded = 3;
        copy_error(err, err_len, g_nvdec.error);
        pthread_mutex_unlock(&g_nvdec_mutex);
        return -1;
    }
    *(void **)(&g_nvdec.get_decoder_caps) = dlsym(g_nvdec.lib, "cuvidGetDecoderCaps");
    g_nvdec.loaded = 2;
    pthread_mutex_unlock(&g_nvdec_mutex);
    return 0;
}

static void nvdec_set_failed(PwsNvDec *d, const char *what, int cu) {
    d->failed = 1;
    snprintf(d->last_error, sizeof(d->last_error), "%s: error %d", what, cu);
}

static CUVIDDECODECREATEINFO nvdec_fill_create_info(const CUVIDEOFORMAT *fmt,
                                                    uint32_t surfaces) {
    CUVIDDECODECREATEINFO info;
    memset(&info, 0, sizeof(info));
    info.ulWidth = fmt->coded_width;
    info.ulHeight = fmt->coded_height;
    info.ulNumDecodeSurfaces = surfaces;
    info.CodecType = cudaVideoCodec_H264;
    info.ChromaFormat = fmt->chroma_format;
    info.ulCreationFlags = cudaVideoCreate_PreferCUVID;
    info.bitDepthMinus8 = fmt->bit_depth_luma_minus8;
    info.ulMaxWidth = fmt->coded_width;
    info.ulMaxHeight = fmt->coded_height;
    info.display_area.left = (short)fmt->display_area.left;
    info.display_area.top = (short)fmt->display_area.top;
    info.display_area.right = (short)fmt->display_area.right;
    info.display_area.bottom = (short)fmt->display_area.bottom;
    uint32_t disp_w = (uint32_t)(fmt->display_area.right - fmt->display_area.left);
    uint32_t disp_h = (uint32_t)(fmt->display_area.bottom - fmt->display_area.top);
    uint32_t target_w = (disp_w + 1u) & ~1u;
    uint32_t target_h = (disp_h + 1u) & ~1u;
    info.ulTargetWidth = target_w;
    info.ulTargetHeight = target_h;
    info.ulNumOutputSurfaces = 1;
    info.OutputFormat = cudaVideoSurfaceFormat_NV12;
    info.DeinterlaceMode = cudaVideoDeinterlaceMode_Weave;
    info.target_rect.left = 0;
    info.target_rect.top = 0;
    info.target_rect.right = (short)target_w;
    info.target_rect.bottom = (short)target_h;
    return info;
}

static int CUDAAPI nvdec_on_sequence(void *opaque, CUVIDEOFORMAT *fmt) {
    PwsNvDec *d = (PwsNvDec *)opaque;
    if (!fmt || fmt->codec != cudaVideoCodec_H264 ||
        fmt->chroma_format != cudaVideoChromaFormat_420 ||
        fmt->bit_depth_luma_minus8 != 0) {
        d->failed = 1;
        snprintf(d->last_error, sizeof(d->last_error),
                 "NVDEC: only H.264 8-bit 4:2:0 is supported");
        return 0;
    }
    uint32_t surfaces = (uint32_t)fmt->min_num_decode_surfaces + 3u;
    if (surfaces < 4u) surfaces = 4u;
    if (surfaces > PWS_NVDEC_MAX_SURFACES) surfaces = PWS_NVDEC_MAX_SURFACES;
    CUVIDDECODECREATEINFO info = nvdec_fill_create_info(fmt, surfaces);

    if (d->coder) {
        CUresult res = g_nvdec.destroy_decoder(d->coder);
        if (res != 0) {
            nvdec_set_failed(d, "cuvidDestroyDecoder", res);
            return 0;
        }
        d->coder = NULL;
    }
    CUvideodecoder coder = NULL;
    CUresult res = g_nvdec.create_decoder(&coder, &info);
    if (res != 0 || !coder) {
        nvdec_set_failed(d, "cuvidCreateDecoder", res);
        return 0;
    }
    d->coder = coder;
    d->coded_width = fmt->coded_width;
    d->coded_height = fmt->coded_height;
    d->display_width = (uint32_t)(fmt->display_area.right - fmt->display_area.left);
    d->display_height = (uint32_t)(fmt->display_area.bottom - fmt->display_area.top);
    d->target_width = info.ulTargetWidth;
    d->target_height = info.ulTargetHeight;
    d->num_surfaces = surfaces;
    d->sequence_changed = 1;
    return (int)surfaces;
}

static int CUDAAPI nvdec_on_decode(void *opaque, CUVIDPICPARAMS *pic) {
    PwsNvDec *d = (PwsNvDec *)opaque;
    if (!d->coder || !pic) {
        d->failed = 1;
        snprintf(d->last_error, sizeof(d->last_error), "NVDEC: decoder not created");
        return 0;
    }
    CUresult res = g_nvdec.decode_picture(d->coder, pic);
    if (res != 0) {
        nvdec_set_failed(d, "cuvidDecodePicture", res);
        return 0;
    }
    return 1;
}

/* Копирует NV12-кадр из картированной CUDA-поверхности в буфер декодера. */
static int nvdec_copy_mapped(PwsNvDec *d, CUdeviceptr devptr, uint32_t pitch,
                             uint32_t coded_h, char *err, size_t err_len) {
    uint32_t aligned_h = (coded_h + 1u) & ~1u;
    uint32_t chroma_off = pitch * aligned_h;
    size_t need = (size_t)chroma_off + (size_t)pitch * (aligned_h / 2u);
    if (need > d->frame_cap) {
        uint8_t *next = (uint8_t *)realloc(d->frame_buf, need);
        if (!next) {
            copy_error(err, err_len, "NVDEC: out of memory for NV12 frame");
            return -1;
        }
        d->frame_buf = next;
        d->frame_cap = need;
    }
    CUresult res = g_cuda.memcpy_dtoh(d->frame_buf, devptr, need);
    if (res != 0) {
        snprintf(err, err_len, "NVDEC: cuMemcpyDtoH error %d", res);
        return -1;
    }
    d->out_width = d->target_width;
    d->out_height = d->target_height;
    d->out_stride = pitch;
    d->out_chroma_offset = chroma_off;
    return 0;
}

static int CUDAAPI nvdec_on_display(void *opaque, CUVIDPARSERDISPINFO *disp) {
    PwsNvDec *d = (PwsNvDec *)opaque;
    if (!disp) return 1;
    if (!d->coder) {
        d->failed = 1;
        snprintf(d->last_error, sizeof(d->last_error), "NVDEC: frame display without decoder");
        return 0;
    }
    CUVIDPROCPARAMS pp;
    memset(&pp, 0, sizeof(pp));
    pp.progressive_frame = 1;
    pp.output_stream = NULL;
    unsigned long long devptr = 0;
    unsigned int pitch = 0;
    CUresult res = g_nvdec.map_video_frame(d->coder, disp->picture_index, &devptr,
                                           &pitch, &pp);
    if (res != 0 || devptr == 0 || pitch == 0) {
        nvdec_set_failed(d, "cuvidMapVideoFrame", res);
        return 0;
    }
    char err[256] = {0};
    /* cuvidMapVideoFrame возвращает уже кадрированную display-поверхность
     * (target_width x target_height), поэтому копируем target_height строк,
     * а не coded_height. */
    int ok = nvdec_copy_mapped(d, (CUdeviceptr)devptr, (uint32_t)pitch,
                               d->target_height, err, sizeof(err));
    CUresult unmap_res = g_nvdec.unmap_video_frame(d->coder, devptr);
    if (ok != 0) {
        copy_error(d->last_error, sizeof(d->last_error), err);
        d->failed = 1;
        return 0;
    }
    if (unmap_res != 0) {
        snprintf(d->last_error, sizeof(d->last_error),
                 "cuvidUnmapVideoFrame: error %d", unmap_res);
        d->failed = 1;
        return 0;
    }
    d->have_frame = 1;
    d->frame_pts = (uint64_t)disp->timestamp;
    return 1;
}

int pws_nvdec_capabilities(int *h264_dec, int *max_width, int *max_height,
                           char *err, size_t err_len) {
    if (err && err_len) err[0] = '\0';
    if (h264_dec) *h264_dec = 0;
    if (max_width) *max_width = 0;
    if (max_height) *max_height = 0;
    if (nvdec_cuda_load(err, err_len) != 0) return -1;
    if (nvdec_load(err, err_len) != 0) return -1;
    if (!g_nvdec.get_decoder_caps) {
        /* Без cuvidGetDecoderCaps считаем, что H.264 NVDEC доступен. */
        if (h264_dec) *h264_dec = 1;
        if (max_width) *max_width = 4096;
        if (max_height) *max_height = 4096;
        return 0;
    }
    if (nvdec_cuda_current(err, err_len) != 0) return -1;
    CUVIDDECODECAPS caps;
    memset(&caps, 0, sizeof(caps));
    caps.eCodecType = cudaVideoCodec_H264;
    caps.eChromaFormat = cudaVideoChromaFormat_420;
    caps.nBitDepthMinus8 = 0;
    CUresult res = g_nvdec.get_decoder_caps(&caps);
    if (res != 0) {
        snprintf(err, err_len, "cuvidGetDecoderCaps: error %d", res);
        return -1;
    }
    if (h264_dec) *h264_dec = caps.bIsSupported ? 1 : 0;
    if (max_width) *max_width = (int)caps.nMaxWidth;
    if (max_height) *max_height = (int)caps.nMaxHeight;
    return caps.bIsSupported ? 0 : 1;
}

PwsNvDec *pws_nvdec_create(char *err, size_t err_len) {
    if (err && err_len) err[0] = '\0';
    if (nvdec_cuda_load(err, err_len) != 0) return NULL;
    if (nvdec_load(err, err_len) != 0) return NULL;
    PwsNvDec *d = (PwsNvDec *)calloc(1, sizeof(*d));
    if (!d) {
        copy_error(err, err_len, "NVDEC: out of memory");
        return NULL;
    }
    pthread_mutex_init(&d->mutex, NULL);
    CUVIDPARSERPARAMS params;
    memset(&params, 0, sizeof(params));
    params.CodecType = cudaVideoCodec_H264;
    params.ulMaxNumDecodeSurfaces = 1;
    params.ulClockRate = 10000000u;
    params.ulErrorThreshold = 0;
    params.ulMaxDisplayDelay = 0;
    params.bAnnexb = 0;
    params.pUserData = d;
    params.pfnSequenceCallback = nvdec_on_sequence;
    params.pfnDecodePicture = nvdec_on_decode;
    params.pfnDisplayPicture = nvdec_on_display;
    CUvideoparser parser = NULL;
    CUresult res = g_nvdec.create_parser(&parser, &params);
    if (res != 0 || !parser) {
        snprintf(err, err_len, "cuvidCreateVideoParser: error %d", res);
        pthread_mutex_destroy(&d->mutex);
        free(d);
        return NULL;
    }
    d->parser = parser;
    return d;
}

void pws_nvdec_destroy(PwsNvDec *d) {
    if (!d) return;
    pthread_mutex_lock(&d->mutex);
    char err[128];
    if (d->parser) {
        if (nvdec_cuda_load(err, sizeof(err)) == 0) nvdec_cuda_current(err, sizeof(err));
        g_nvdec.destroy_parser(d->parser);
        d->parser = NULL;
    }
    if (d->coder) {
        if (nvdec_cuda_load(err, sizeof(err)) == 0) nvdec_cuda_current(err, sizeof(err));
        g_nvdec.destroy_decoder(d->coder);
        d->coder = NULL;
    }
    pthread_mutex_unlock(&d->mutex);
    if (d->frame_buf) free(d->frame_buf);
    pthread_mutex_destroy(&d->mutex);
    free(d);
}

int pws_nvdec_decode(PwsNvDec *d, const uint8_t *data, size_t size,
                     PwsNvDecoded *out, char *err, size_t err_len) {
    if (err && err_len) err[0] = '\0';
    if (!d || (!data && size > 0) || !out) {
        copy_error(err, err_len, "NVDEC: invalid arguments");
        return -1;
    }
    memset(out, 0, sizeof(*out));
    pthread_mutex_lock(&d->mutex);
    if (d->failed) {
        copy_error(err, err_len, d->last_error[0] ? d->last_error : "NVDEC: decoder error");
        pthread_mutex_unlock(&d->mutex);
        return -1;
    }
    if (nvdec_cuda_current(err, err_len) != 0) {
        pthread_mutex_unlock(&d->mutex);
        return -1;
    }
    d->have_frame = 0;
    d->sequence_changed = 0;
    CUVIDSOURCEDATAPACKET pkt;
    memset(&pkt, 0, sizeof(pkt));
    pkt.flags = CUVID_PKT_TIMESTAMP;
    pkt.payload_size = (tcu_ulong)size;
    pkt.payload = data;
    pkt.timestamp = 0;
    CUresult res = g_nvdec.parse_video_data(d->parser, &pkt);
    if (res != 0) {
        snprintf(err, err_len, "cuvidParseVideoData: error %d", res);
        pthread_mutex_unlock(&d->mutex);
        return -1;
    }
    if (d->failed) {
        copy_error(err, err_len, d->last_error[0] ? d->last_error : "NVDEC: decode error");
        pthread_mutex_unlock(&d->mutex);
        return -1;
    }
    if (!d->have_frame || !d->frame_buf) {
        pthread_mutex_unlock(&d->mutex);
        return 0;
    }
    out->data = d->frame_buf;
    out->width = d->out_width;
    out->height = d->out_height;
    out->stride = d->out_stride;
    out->chroma_offset = d->out_chroma_offset;
    out->pts = d->frame_pts;
    pthread_mutex_unlock(&d->mutex);
    return 1;
}
