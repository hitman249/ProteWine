/*
 * Небольшой C-мост к VA-API: аппаратное кодирование H.264 (AMD/Intel) и
 * аппаратное декодирование. libva.so.2 / libva-drm.so.2 загружаются через
 * dlopen; VA-API — системный драйверный интерфейс, не входит в дистрибутив.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <va/va.h>
#include <va/va_drmcommon.h>
#include <va/va_enc_h264.h>

#define PWS_MAX_SURFACES 8

typedef struct PwsVaDisplay {
    void *lib;
    void *lib_drm;
    VADisplay dpy;
    int drm_fd;
    int major;
    int minor;
    char vendor[128];
    __typeof__(&vaInitialize) vaInitialize;
    __typeof__(&vaTerminate) vaTerminate;
    __typeof__(&vaQueryVendorString) vaQueryVendorString;
    __typeof__(&vaQueryConfigProfiles) vaQueryConfigProfiles;
    __typeof__(&vaQueryConfigEntrypoints) vaQueryConfigEntrypoints;
    __typeof__(&vaGetConfigAttributes) vaGetConfigAttributes;
    __typeof__(&vaCreateConfig) vaCreateConfig;
    __typeof__(&vaDestroyConfig) vaDestroyConfig;
    __typeof__(&vaCreateContext) vaCreateContext;
    __typeof__(&vaDestroyContext) vaDestroyContext;
    __typeof__(&vaCreateSurfaces) vaCreateSurfaces;
    __typeof__(&vaDestroySurfaces) vaDestroySurfaces;
    __typeof__(&vaCreateBuffer) vaCreateBuffer;
    __typeof__(&vaDestroyBuffer) vaDestroyBuffer;
    __typeof__(&vaMapBuffer) vaMapBuffer;
    __typeof__(&vaUnmapBuffer) vaUnmapBuffer;
    __typeof__(&vaBeginPicture) vaBeginPicture;
    __typeof__(&vaRenderPicture) vaRenderPicture;
    __typeof__(&vaEndPicture) vaEndPicture;
    __typeof__(&vaSyncSurface) vaSyncSurface;
    __typeof__(&vaCreateImage) vaCreateImage;
    __typeof__(&vaDestroyImage) vaDestroyImage;
    __typeof__(&vaPutImage) vaPutImage;
    __typeof__(&vaDeriveImage) vaDeriveImage;
    __typeof__(&vaGetImage) vaGetImage;
    __typeof__(&vaExportSurfaceHandle) vaExportSurfaceHandle;
    __typeof__(&vaQuerySurfaceStatus) vaQuerySurfaceStatus;
    __typeof__(&vaQuerySurfaceAttributes) vaQuerySurfaceAttributes;
    __typeof__(&vaErrorStr) vaErrorStr;
    VADisplay (*vaGetDisplayDRM)(int fd);
} PwsVaDisplay;

#define VA_LOAD(api, field, sym) \
    do { \
        *(void **)(&(api)->field) = dlsym((api)->lib, #sym); \
        if (!(api)->field) { \
            snprintf(err, err_len, "libva: symbol %s not found", #sym); \
            dlclose((api)->lib); \
            return NULL; \
        } \
    } while (0)

static void va_error(const char *what, VAStatus status, char *err, size_t err_len) {
    if (err && err_len) {
        snprintf(err, err_len, "%s: VAStatus %d", what, (int)status);
    }
}

PwsVaDisplay *pws_va_open(const char *render_node, char *err, size_t err_len) {
    if (err && err_len) err[0] = '\0';
    PwsVaDisplay *d = calloc(1, sizeof(*d));
    if (!d) {
        if (err && err_len) snprintf(err, err_len, "out of memory");
        return NULL;
    }
    d->drm_fd = -1;
    d->dpy = NULL;
    d->lib = dlopen("libva.so.2", RTLD_NOW | RTLD_GLOBAL);
    if (!d->lib) d->lib = dlopen("libva.so", RTLD_NOW | RTLD_GLOBAL);
    if (!d->lib) {
        snprintf(err, err_len, "libva.so.2 not found: install libva2");
        free(d);
        return NULL;
    }
    d->lib_drm = dlopen("libva-drm.so.2", RTLD_NOW | RTLD_GLOBAL);
    if (!d->lib_drm) d->lib_drm = dlopen("libva-drm.so", RTLD_NOW | RTLD_GLOBAL);
    if (!d->lib_drm) {
        snprintf(err, err_len, "libva-drm.so.2 not found: install libva-drm2");
        dlclose(d->lib);
        free(d);
        return NULL;
    }
    VA_LOAD(d, vaInitialize, vaInitialize);
    VA_LOAD(d, vaTerminate, vaTerminate);
    VA_LOAD(d, vaQueryVendorString, vaQueryVendorString);
    VA_LOAD(d, vaQueryConfigProfiles, vaQueryConfigProfiles);
    VA_LOAD(d, vaQueryConfigEntrypoints, vaQueryConfigEntrypoints);
    VA_LOAD(d, vaGetConfigAttributes, vaGetConfigAttributes);
    VA_LOAD(d, vaCreateConfig, vaCreateConfig);
    VA_LOAD(d, vaDestroyConfig, vaDestroyConfig);
    VA_LOAD(d, vaCreateContext, vaCreateContext);
    VA_LOAD(d, vaDestroyContext, vaDestroyContext);
    VA_LOAD(d, vaCreateSurfaces, vaCreateSurfaces);
    VA_LOAD(d, vaDestroySurfaces, vaDestroySurfaces);
    VA_LOAD(d, vaCreateBuffer, vaCreateBuffer);
    VA_LOAD(d, vaDestroyBuffer, vaDestroyBuffer);
    VA_LOAD(d, vaMapBuffer, vaMapBuffer);
    VA_LOAD(d, vaUnmapBuffer, vaUnmapBuffer);
    VA_LOAD(d, vaBeginPicture, vaBeginPicture);
    VA_LOAD(d, vaRenderPicture, vaRenderPicture);
    VA_LOAD(d, vaEndPicture, vaEndPicture);
    VA_LOAD(d, vaSyncSurface, vaSyncSurface);
    VA_LOAD(d, vaCreateImage, vaCreateImage);
    VA_LOAD(d, vaDestroyImage, vaDestroyImage);
    VA_LOAD(d, vaPutImage, vaPutImage);
    VA_LOAD(d, vaDeriveImage, vaDeriveImage);
    VA_LOAD(d, vaGetImage, vaGetImage);
    VA_LOAD(d, vaExportSurfaceHandle, vaExportSurfaceHandle);
    VA_LOAD(d, vaQuerySurfaceStatus, vaQuerySurfaceStatus);
    VA_LOAD(d, vaQuerySurfaceAttributes, vaQuerySurfaceAttributes);
    VA_LOAD(d, vaErrorStr, vaErrorStr);
    *(void **)(&d->vaGetDisplayDRM) = dlsym(d->lib_drm, "vaGetDisplayDRM");
    if (!d->vaGetDisplayDRM) {
        snprintf(err, err_len, "libva-drm: vaGetDisplayDRM not found");
        dlclose(d->lib_drm);
        dlclose(d->lib);
        free(d);
        return NULL;
    }
    const char *node = (render_node && render_node[0]) ? render_node : "/dev/dri/renderD128";
    d->drm_fd = open(node, O_RDWR | O_CLOEXEC);
    if (d->drm_fd < 0) {
        snprintf(err, err_len, "failed to open %s: %s", node, strerror(errno));
        dlclose(d->lib_drm);
        dlclose(d->lib);
        free(d);
        return NULL;
    }
    d->dpy = d->vaGetDisplayDRM(d->drm_fd);
    if (!d->dpy) {
        snprintf(err, err_len, "vaGetDisplayDRM(%s) returned NULL", node);
        close(d->drm_fd);
        dlclose(d->lib_drm);
        dlclose(d->lib);
        free(d);
        return NULL;
    }
    int major = 0, minor = 0;
    VAStatus st = d->vaInitialize(d->dpy, &major, &minor);
    if (st != VA_STATUS_SUCCESS) {
        char tmp[128];
        va_error("vaInitialize", st, tmp, sizeof(tmp));
        snprintf(err, err_len, "%s (%s)", tmp, node);
        close(d->drm_fd);
        dlclose(d->lib_drm);
        dlclose(d->lib);
        free(d);
        return NULL;
    }
    d->major = major;
    d->minor = minor;
    const char *vendor = d->vaQueryVendorString(d->dpy);
    snprintf(d->vendor, sizeof(d->vendor), "%s", vendor ? vendor : "unknown");
    return d;
}

void pws_va_close(PwsVaDisplay *d) {
    if (!d) return;
    if (d->dpy) d->vaTerminate(d->dpy);
    if (d->drm_fd >= 0) close(d->drm_fd);
    if (d->lib_drm) dlclose(d->lib_drm);
    if (d->lib) dlclose(d->lib);
    free(d);
}

static int query_entrypoint(PwsVaDisplay *d, VAProfile profile, VAEntrypoint ep) {
    VAEntrypoint entries[64];
    int count = 64;
    if (d->vaQueryConfigEntrypoints(d->dpy, profile, entries, &count) != VA_STATUS_SUCCESS) return 0;
    for (int i = 0; i < count; i++) {
        if (entries[i] == ep) return 1;
    }
    return 0;
}

static int profile_supported(PwsVaDisplay *d, VAProfile profile) {
    VAProfile profiles[128];
    int count = 128;
    if (d->vaQueryConfigProfiles(d->dpy, profiles, &count) != VA_STATUS_SUCCESS) return 0;
    for (int i = 0; i < count; i++) {
        if (profiles[i] == profile) return 1;
    }
    return 0;
}

static int has_codec(PwsVaDisplay *d, const VAProfile *profiles, int nprof, VAEntrypoint ep) {
    for (int i = 0; i < nprof; i++) {
        if (query_entrypoint(d, profiles[i], ep)) return 1;
    }
    return 0;
}

int pws_va_capabilities(PwsVaDisplay *d, int *h264_enc, int *h264_dec,
                        int *hevc_enc, int *hevc_dec, int *av1_enc, int *av1_dec) {
    if (h264_enc) {
        const VAProfile p[] = {VAProfileH264High, VAProfileH264Main, VAProfileH264ConstrainedBaseline};
        *h264_enc = has_codec(d, p, 3, VAEntrypointEncSlice) || has_codec(d, p, 3, VAEntrypointEncSliceLP);
    }
    if (h264_dec) {
        const VAProfile p[] = {VAProfileH264High, VAProfileH264Main, VAProfileH264ConstrainedBaseline};
        *h264_dec = has_codec(d, p, 3, VAEntrypointVLD);
    }
#ifdef VAProfileHEVCMain
    if (hevc_enc) {
        const VAProfile p[] = {VAProfileHEVCMain};
        *hevc_enc = has_codec(d, p, 1, VAEntrypointEncSlice) || has_codec(d, p, 1, VAEntrypointEncSliceLP);
    }
    if (hevc_dec) {
        const VAProfile p[] = {VAProfileHEVCMain};
        *hevc_dec = has_codec(d, p, 1, VAEntrypointVLD);
    }
#else
    if (hevc_enc) *hevc_enc = 0;
    if (hevc_dec) *hevc_dec = 0;
#endif
#ifdef VAProfileAV1Profile0
    if (av1_enc) {
        const VAProfile p[] = {VAProfileAV1Profile0};
        *av1_enc = has_codec(d, p, 1, VAEntrypointEncSlice) || has_codec(d, p, 1, VAEntrypointEncSliceLP);
    }
    if (av1_dec) {
        const VAProfile p[] = {VAProfileAV1Profile0};
        *av1_dec = has_codec(d, p, 1, VAEntrypointVLD);
    }
#else
    if (av1_enc) *av1_enc = 0;
    if (av1_dec) *av1_dec = 0;
#endif
    return 0;
}

const char *pws_va_vendor(PwsVaDisplay *d) { return d ? d->vendor : "unknown"; }

/* ───────────────────── H.264 bitstream: SPS/PPS ───────────────────── */

typedef struct BitWriter {
    uint8_t *buf;
    size_t cap;
    size_t len;
    uint32_t bits;
    int nbits;
    int error;
} BitWriter;

static void bw_put_bit(BitWriter *bw, int bit) {
    if (bw->error) return;
    bw->bits = (bw->bits << 1) | (bit ? 1u : 0u);
    bw->nbits++;
    if (bw->nbits == 8) {
        if (bw->len >= bw->cap) { bw->error = 1; return; }
        bw->buf[bw->len++] = (uint8_t)bw->bits;
        bw->bits = 0;
        bw->nbits = 0;
    }
}

static void bw_put(BitWriter *bw, uint32_t value, int nbits) {
    for (int i = nbits - 1; i >= 0 && !bw->error; i--) bw_put_bit(bw, (value >> i) & 1);
}

static void bw_ue(BitWriter *bw, uint32_t value) {
    uint32_t code = value + 1;
    int len = 0;
    for (uint32_t v = code; v; v >>= 1) len++;
    for (int i = 1; i < len; i++) bw_put_bit(bw, 0);
    bw_put(bw, code, len);
}

static void bw_se(BitWriter *bw, int32_t value) {
    uint32_t code = value <= 0 ? (uint32_t)(-2 * value) : (uint32_t)(2 * value - 1);
    bw_ue(bw, code);
}

static void bw_trailing(BitWriter *bw) {
    bw_put_bit(bw, 1);
    while (bw->nbits != 0) bw_put_bit(bw, 0);
}

static int append_ebsp(uint8_t *dst, size_t cap, const uint8_t *rbsp, size_t len, int nal_header) {
    size_t out = 0;
    /* Packed sequence header VA-API ожидает в Annex-B (как FFmpeg VAAPI):
     * каждый NAL (SPS и PPS) начинается со start code 00 00 00 01. */
    static const uint8_t start_code[4] = {0, 0, 0, 1};
    if (out + 4 <= cap) {
        memcpy(dst, start_code, 4);
        out += 4;
    }
    if (out < cap) dst[out++] = (uint8_t)nal_header;
    int zeros = 0;
    for (size_t i = 0; i < len; i++) {
        uint8_t byte = rbsp[i];
        if (zeros >= 2 && byte <= 3) {
            if (out < cap) dst[out++] = 3;
            zeros = 0;
        }
        if (out < cap) dst[out++] = byte;
        if (byte == 0) zeros++; else zeros = 0;
    }
    return (int)out;
}

static uint8_t h264_level_for(uint32_t mb_w, uint32_t mb_h, uint32_t fps) {
    uint64_t mb_per_sec = (uint64_t)mb_w * mb_h * fps;
    uint64_t mb_frame = (uint64_t)mb_w * mb_h;
    if (mb_per_sec > 2073600ULL || mb_frame > 36864ULL) return 62;
    if (mb_per_sec > 983040ULL) return 52;
    if (mb_per_sec > 522240ULL) return 51;
    if (mb_per_sec > 245760ULL || mb_frame > 8192ULL) return 42;
    if (mb_per_sec > 108000ULL || mb_frame > 3600ULL) return 41;
    return 40;
}

static int write_sps(uint8_t *out, size_t cap, uint32_t width, uint32_t height,
                     uint32_t fps, uint32_t aligned_w, uint32_t aligned_h,
                     uint8_t profile_idc) {
    uint32_t mb_w = aligned_w / 16;
    uint32_t mb_h = aligned_h / 16;
    uint8_t level = h264_level_for(mb_w, mb_h, fps);

    uint8_t rbsp[512];
    BitWriter bw = {rbsp, sizeof(rbsp), 0, 0, 0, 0};
    bw_put(&bw, profile_idc, 8);
    bw_put(&bw, 0, 8);            /* constraint flags */
    bw_put(&bw, level, 8);
    bw_ue(&bw, 0);                /* sps id */
    if (profile_idc == 100) {
        bw_ue(&bw, 1);            /* chroma_format_idc */
        bw_ue(&bw, 0);            /* bit_depth_luma_minus8 */
        bw_ue(&bw, 0);            /* bit_depth_chroma_minus8 */
        bw_put_bit(&bw, 0);       /* qpprime_y_zero_transform_bypass_flag */
        bw_put_bit(&bw, 0);       /* seq_scaling_matrix_present_flag */
    }
    bw_ue(&bw, 4);                /* log2_max_frame_num_minus4 */
    bw_ue(&bw, 0);                /* pic_order_cnt_type */
    bw_ue(&bw, 4);                /* log2_max_pic_order_cnt_lsb_minus4 */
    bw_ue(&bw, 1);                /* max_num_ref_frames */
    bw_put_bit(&bw, 0);           /* gaps_in_frame_num_value_allowed_flag */
    bw_ue(&bw, mb_w - 1);
    bw_ue(&bw, mb_h - 1);
    bw_put_bit(&bw, 1);           /* frame_mbs_only_flag */
    bw_put_bit(&bw, 1);           /* direct_8x8_inference_flag */

    uint32_t crop_right = (aligned_w - width) / 2;
    uint32_t crop_bottom = (aligned_h - height) / 2;
    int crop = crop_right > 0 || crop_bottom > 0;
    bw_put_bit(&bw, crop);
    if (crop) {
        bw_ue(&bw, 0);            /* left */
        bw_ue(&bw, crop_right);
        bw_ue(&bw, 0);            /* top */
        bw_ue(&bw, crop_bottom);
    }
    bw_put_bit(&bw, 1);           /* vui_parameters_present_flag */
    bw_put_bit(&bw, 0);           /* aspect_ratio_info_present_flag */
    bw_put_bit(&bw, 0);           /* overscan_info_present_flag */
    bw_put_bit(&bw, 0);           /* video_signal_type_present_flag */
    bw_put_bit(&bw, 0);           /* chroma_loc_info_present_flag */
    bw_put_bit(&bw, 1);           /* timing_info_present_flag */
    bw_put(&bw, 1, 32);           /* num_units_in_tick */
    bw_put(&bw, fps * 2, 32);     /* time_scale */
    bw_put_bit(&bw, 1);           /* fixed_frame_rate_flag */
    bw_put_bit(&bw, 0);           /* nal_hrd_parameters_present_flag */
    bw_put_bit(&bw, 0);           /* vcl_hrd_parameters_present_flag */
    bw_put_bit(&bw, 0);           /* pic_struct_present_flag */
    bw_put_bit(&bw, 1);           /* bitstream_restriction_flag */
    bw_put_bit(&bw, 1);           /* motion_vectors_over_pic_boundaries_flag */
    bw_ue(&bw, 0);                /* max_bytes_per_pic_denom */
    bw_ue(&bw, 0);                /* max_bits_per_mb_denom */
    bw_ue(&bw, 15);               /* log2_max_mv_length_horizontal */
    bw_ue(&bw, 15);               /* log2_max_mv_length_vertical */
    bw_ue(&bw, 0);                /* max_num_reorder_frames */
    bw_ue(&bw, 1);                /* max_dec_frame_buffering */
    bw_trailing(&bw);
    if (bw.error) return -1;
    return append_ebsp(out, cap, rbsp, bw.len, 0x67);
}

static int write_pps(uint8_t *out, size_t cap, uint8_t profile_idc) {
    int high = profile_idc == 100;
    int cabac = profile_idc != 66;
    uint8_t rbsp[64];
    BitWriter bw = {rbsp, sizeof(rbsp), 0, 0, 0, 0};
    bw_ue(&bw, 0);                /* pic_parameter_set_id */
    bw_ue(&bw, 0);                /* seq_parameter_set_id */
    bw_put_bit(&bw, cabac);       /* entropy_coding_mode_flag */
    bw_put_bit(&bw, 0);           /* bottom_field_pic_order_in_frame_present */
    bw_ue(&bw, 0);                /* num_slice_groups_minus1 */
    bw_ue(&bw, 0);                /* num_ref_idx_l0_default_active_minus1 */
    bw_ue(&bw, 0);                /* num_ref_idx_l1_default_active_minus1 */
    bw_put_bit(&bw, 0);           /* weighted_pred_flag */
    bw_put(&bw, 0, 2);            /* weighted_bipred_idc */
    bw_se(&bw, 0);                /* pic_init_qp_minus26 */
    bw_se(&bw, 0);                /* pic_init_qs_minus26 */
    bw_se(&bw, 0);                /* chroma_qp_index_offset */
    bw_put_bit(&bw, 1);           /* deblocking_filter_control_present_flag */
    bw_put_bit(&bw, 0);           /* constrained_intra_pred_flag */
    bw_put_bit(&bw, 0);           /* redundant_pic_cnt_present_flag */
    if (high) {
        bw_put_bit(&bw, 1);       /* transform_8x8_mode_flag */
        bw_put_bit(&bw, 0);       /* pic_scaling_matrix_present_flag */
        bw_se(&bw, 0);            /* second_chroma_qp_index_offset */
    }
    bw_trailing(&bw);
    if (bw.error) return -1;
    return append_ebsp(out, cap, rbsp, bw.len, 0x68);
}

/* Packed slice_header() для VA-API (VAEncPackedHeaderH264_Slice).
 *
 * Драйвер (Mesa radeonsi/KWin-путь VCN) без этого буфера отдаёт «голый» срез
 * без start code/NAL-заголовка и игнорирует packed SPS/PPS — клиент не может
 * собрать ни одного кадра. Поля обязаны совпадать с VAEncSliceParameterBufferH264
 * и с SPS/PPS из write_sps()/write_pps(); rbsp_trailing_bits здесь не пишем:
 * за заголовком аппаратный entropy coder сам продолжает slice_data() (для
 * CABAC — с границы байта, добитой cabac_alignment_one_bit). */
static int build_slice_header(uint8_t *out, size_t cap,
                              const VAEncSliceParameterBufferH264 *slice,
                              uint16_t frame_num, uint16_t poc_lsb,
                              int keyframe, int entropy_coding) {
    uint8_t rbsp[96];
    BitWriter bw = {rbsp, sizeof(rbsp), 0, 0, 0, 0};
    bw_ue(&bw, slice->macroblock_address); /* first_mb_in_slice */
    bw_ue(&bw, slice->slice_type);         /* 2 = I/IDR, 0 = P */
    bw_ue(&bw, slice->pic_parameter_set_id);
    bw_put(&bw, frame_num, 8);             /* log2_max_frame_num_minus4 + 4 */
    if (keyframe) {
        bw_ue(&bw, slice->idr_pic_id);
    }
    bw_put(&bw, poc_lsb, 8);               /* log2_max_pic_order_cnt_lsb_minus4 + 4 */
    if (!keyframe) {
        bw_put_bit(&bw, 0);                /* num_ref_idx_active_override_flag */
        bw_put_bit(&bw, 0);                /* ref_pic_list_modification_flag_l0 */
    }
    /* Все кадры опорные (nal_ref_idc != 0): dec_ref_pic_marking(). */
    if (keyframe) {
        bw_put_bit(&bw, 0);                /* no_output_of_prior_pics_flag */
        bw_put_bit(&bw, 0);                /* long_term_reference_flag */
    } else {
        bw_put_bit(&bw, 0);                /* adaptive_ref_pic_marking_mode_flag */
    }
    if (entropy_coding && !keyframe) {
        bw_ue(&bw, slice->cabac_init_idc);
    }
    bw_se(&bw, slice->slice_qp_delta);
    bw_ue(&bw, slice->disable_deblocking_filter_idc);
    if (slice->disable_deblocking_filter_idc != 1) {
        bw_se(&bw, slice->slice_alpha_c0_offset_div2);
        bw_se(&bw, slice->slice_beta_offset_div2);
    }
    /* CABAC: cabac_alignment_one_bit до границы байта; CAVLC: нули. */
    while (bw.nbits != 0) {
        bw_put_bit(&bw, entropy_coding ? 1 : 0);
    }
    if (bw.error) return -1;
    int nal_header = keyframe ? 0x65 : 0x41; /* IDR: ref_idc=3/type=5, P: ref_idc=2/type=1 */
    return append_ebsp(out, cap, rbsp, bw.len, nal_header);
}

/* ───────────────────── VA-API кодировщик ───────────────────── */

typedef struct PwsVaEncoder {
    PwsVaDisplay *d;
    VAConfigID config;
    VAContextID context;
    VAProfile profile;
    VAEntrypoint entrypoint;
    uint32_t rc_mode;
    uint32_t width, height;
    uint32_t aligned_w, aligned_h;
    uint32_t mb_w, mb_h;
    uint32_t fps;
    uint8_t profile_idc;
    uint8_t entropy_coding;
    uint8_t transform_8x8;
    uint8_t packed_slice;
    uint32_t bitrate_bps;
    uint32_t applied_bitrate;
    uint32_t intra_period;
    int32_t frame_count;
    int force_keyframe;
    int have_ref;
    uint16_t frame_num;
    uint16_t idr_pic_id;
    uint32_t poc;
    uint16_t ref_frame_num;
    int32_t ref_poc;
    VASurfaceID input_surfaces[3];
    int input_count;
    int input_next;
    VASurfaceID recon_surfaces[3];
    int recon_count;
    int recon_next;
    int ref_recon_index;
    VAImage upload_image;
    int have_image;
    int image_w, image_h;
    uint8_t sps[512];
    int sps_len;
    uint8_t pps[128];
    int pps_len;
    int sequence_sent;
} PwsVaEncoder;

static VAStatus create_buffer(PwsVaDisplay *d, VAContextID ctx, VABufferType type,
                              unsigned int size, unsigned int num, const void *data, VABufferID *id) {
    return d->vaCreateBuffer(d->dpy, ctx, type, size, num, (void *)data, id);
}

static int make_surface(PwsVaDisplay *d, uint32_t width, uint32_t height, VASurfaceID *id) {
    VASurfaceAttrib attrs[2];
    memset(attrs, 0, sizeof(attrs));
    attrs[0].type = VASurfaceAttribPixelFormat;
    attrs[0].flags = VA_SURFACE_ATTRIB_SETTABLE;
    attrs[0].value.type = VAGenericValueTypeInteger;
    attrs[0].value.value.i = VA_FOURCC_NV12;
    VAStatus st = d->vaCreateSurfaces(d->dpy, VA_RT_FORMAT_YUV420, width, height, id, 1, attrs, 1);
    if (st != VA_STATUS_SUCCESS) {
        /* Некоторые драйверы не любят PixelFormat-атрибут при создании под encode. */
        st = d->vaCreateSurfaces(d->dpy, VA_RT_FORMAT_YUV420, width, height, id, 1, NULL, 0);
    }
    return st == VA_STATUS_SUCCESS ? 0 : -1;
}

void pws_va_encoder_destroy(PwsVaEncoder *enc);

PwsVaEncoder *pws_va_encoder_create(PwsVaDisplay *d, uint32_t width, uint32_t height,
                                    uint32_t fps, uint32_t bitrate_bps, uint32_t intra_period,
                                    char *err, size_t err_len) {
    if (!d || width < 16 || height < 16 || fps == 0) {
        snprintf(err, err_len, "invalid VA encoder parameters");
        return NULL;
    }
    uint32_t aligned_w = (width + 15) & ~15u;
    uint32_t aligned_h = (height + 15) & ~15u;
    const VAProfile profiles[] = {VAProfileH264High, VAProfileH264Main, VAProfileH264ConstrainedBaseline};
    VAProfile chosen = VAProfileNone;
    VAEntrypoint entry = VAEntrypointEncSlice;
    for (int i = 0; i < 3 && chosen == VAProfileNone; i++) {
        if (!profile_supported(d, profiles[i])) continue;
        if (query_entrypoint(d, profiles[i], VAEntrypointEncSlice)) {
            chosen = profiles[i]; entry = VAEntrypointEncSlice; break;
        }
        if (query_entrypoint(d, profiles[i], VAEntrypointEncSliceLP)) {
            chosen = profiles[i]; entry = VAEntrypointEncSliceLP; break;
        }
    }
    if (chosen == VAProfileNone) {
        snprintf(err, err_len, "VA-API: hardware H.264 encoder not found (%s)", d->vendor);
        return NULL;
    }
    VAConfigAttrib attrs[6];
    int nattr = 0;
    memset(attrs, 0, sizeof(attrs));
    attrs[nattr].type = VAConfigAttribRTFormat;
    attrs[nattr].value = VA_RT_FORMAT_YUV420;
    nattr++;

    uint32_t rc_mode = VA_RC_CBR;
    VAConfigAttrib rc_attr = {VAConfigAttribRateControl, 0};
    if (d->vaGetConfigAttributes(d->dpy, chosen, entry, &rc_attr, 1) == VA_STATUS_SUCCESS &&
        rc_attr.value != VA_ATTRIB_NOT_SUPPORTED) {
        if (rc_attr.value & VA_RC_CBR) rc_mode = VA_RC_CBR;
        else if (rc_attr.value & VA_RC_VBR_CONSTRAINED) rc_mode = VA_RC_VBR_CONSTRAINED;
        else if (rc_attr.value & VA_RC_VBR) rc_mode = VA_RC_VBR;
        else {
            snprintf(err, err_len, "VA-API: encoder does not support CBR/VBR");
            return NULL;
        }
        attrs[nattr].type = VAConfigAttribRateControl;
        attrs[nattr].value = rc_mode;
        nattr++;
    }
    VAConfigAttrib packed = {VAConfigAttribEncPackedHeaders, 0};
    if (d->vaGetConfigAttributes(d->dpy, chosen, entry, &packed, 1) != VA_STATUS_SUCCESS ||
        !(packed.value & VA_ENC_PACKED_HEADER_SEQUENCE)) {
        snprintf(err, err_len, "VA-API: driver does not support packed sequence headers");
        return NULL;
    }
    uint32_t packed_headers = VA_ENC_PACKED_HEADER_SEQUENCE;
    if (packed.value & VA_ENC_PACKED_HEADER_SLICE) {
        packed_headers |= VA_ENC_PACKED_HEADER_SLICE;
    }
    attrs[nattr].type = VAConfigAttribEncPackedHeaders;
    attrs[nattr].value = packed_headers;
    nattr++;

    VAConfigID config = VA_INVALID_ID;
    VAStatus st = d->vaCreateConfig(d->dpy, chosen, entry, attrs, nattr, &config);
    if (st != VA_STATUS_SUCCESS) {
        char tmp[128];
        va_error("vaCreateConfig", st, tmp, sizeof(tmp));
        snprintf(err, err_len, "%s", tmp);
        return NULL;
    }

    PwsVaEncoder *enc = calloc(1, sizeof(*enc));
    if (!enc) { d->vaDestroyConfig(d->dpy, config); snprintf(err, err_len, "out of memory"); return NULL; }
    enc->d = d;
    enc->config = config;
    enc->profile = chosen;
    enc->entrypoint = entry;
    enc->rc_mode = rc_mode;
    enc->profile_idc = chosen == VAProfileH264High ? 100 : (chosen == VAProfileH264Main ? 77 : 66);
    enc->entropy_coding = enc->profile_idc != 66 ? 1 : 0;
    enc->transform_8x8 = enc->profile_idc == 100 ? 1 : 0;
    enc->packed_slice = (packed_headers & VA_ENC_PACKED_HEADER_SLICE) ? 1 : 0;
    enc->width = width;
    enc->height = height;
    enc->aligned_w = aligned_w;
    enc->aligned_h = aligned_h;
    enc->mb_w = aligned_w / 16;
    enc->mb_h = aligned_h / 16;
    enc->fps = fps;
    enc->bitrate_bps = bitrate_bps;
    enc->applied_bitrate = 0;
    enc->intra_period = intra_period ? intra_period : fps * 2;
    enc->frame_count = 0;
    enc->ref_recon_index = -1;
    enc->context = VA_INVALID_ID;

    for (int i = 0; i < 3; i++) {
        if (make_surface(d, aligned_w, aligned_h, &enc->input_surfaces[i]) != 0) {
            snprintf(err, err_len, "VA-API: failed to create input surface");
            goto fail;
        }
    }
    enc->input_count = 3;
    for (int i = 0; i < 3; i++) {
        if (make_surface(d, aligned_w, aligned_h, &enc->recon_surfaces[i]) != 0) {
            snprintf(err, err_len, "VA-API: failed to create recon surface");
            goto fail;
        }
    }
    enc->recon_count = 3;

    VASurfaceID ctx_surfaces[3];
    memcpy(ctx_surfaces, enc->recon_surfaces, sizeof(ctx_surfaces));
    st = d->vaCreateContext(d->dpy, config, aligned_w, aligned_h, VA_PROGRESSIVE,
                            ctx_surfaces, 3, &enc->context);
    if (st != VA_STATUS_SUCCESS) {
        va_error("vaCreateContext", st, err, err_len);
        goto fail;
    }

    VAImageFormat fmt;
    memset(&fmt, 0, sizeof(fmt));
    fmt.fourcc = VA_FOURCC_NV12;
    fmt.byte_order = VA_LSB_FIRST;
    fmt.bits_per_pixel = 12;
    st = d->vaCreateImage(d->dpy, &fmt, aligned_w, aligned_h, &enc->upload_image);
    if (st != VA_STATUS_SUCCESS) {
        va_error("vaCreateImage", st, err, err_len);
        goto fail;
    }
    enc->have_image = 1;
    enc->image_w = (int)aligned_w;
    enc->image_h = (int)aligned_h;

    enc->sps_len = write_sps(enc->sps, sizeof(enc->sps), width, height, fps, aligned_w, aligned_h, enc->profile_idc);
    enc->pps_len = write_pps(enc->pps, sizeof(enc->pps), enc->profile_idc);
    if (enc->sps_len <= 0 || enc->pps_len <= 0) {
        snprintf(err, err_len, "failed to generate SPS/PPS");
        goto fail;
    }
    return enc;

fail:
    pws_va_encoder_destroy(enc);
    return NULL;
}

void pws_va_encoder_destroy(PwsVaEncoder *enc) {
    if (!enc) return;
    PwsVaDisplay *d = enc->d;
    if (d && enc->context != VA_INVALID_ID) d->vaDestroyContext(d->dpy, enc->context);
    if (d && enc->config != VA_INVALID_ID) d->vaDestroyConfig(d->dpy, enc->config);
    if (d && enc->have_image) d->vaDestroyImage(d->dpy, enc->upload_image.image_id);
    if (d && enc->input_count > 0) d->vaDestroySurfaces(d->dpy, enc->input_surfaces, enc->input_count);
    if (d && enc->recon_count > 0) d->vaDestroySurfaces(d->dpy, enc->recon_surfaces, enc->recon_count);
    free(enc);
}

void pws_va_encoder_set_bitrate(PwsVaEncoder *enc, uint32_t bitrate_bps) {
    if (enc && bitrate_bps > 0) enc->bitrate_bps = bitrate_bps;
}

void pws_va_encoder_request_keyframe(PwsVaEncoder *enc) {
    if (enc) enc->force_keyframe = 1;
}

static int encode_upload(PwsVaEncoder *enc, VASurfaceID surface, const uint8_t *nv12,
                         size_t nv12_size, char *err, size_t err_len) {
    PwsVaDisplay *d = enc->d;
    void *mapped = NULL;
    if (d->vaMapBuffer(d->dpy, enc->upload_image.buf, &mapped) != VA_STATUS_SUCCESS || !mapped) {
        snprintf(err, err_len, "VA-API: vaMapBuffer(upload image) failed");
        return -1;
    }
    uint8_t *dst = (uint8_t *)mapped;
    // Входной буфер — плотный NV12 ровно enc->width x enc->height (как у
    // NVENC-пути). Внутренняя поверхность VA выровнена до 16 макроблоков,
    // поэтому копируем построчно с заполнением хвостовых строк/столбцов.
    uint32_t uv_src_rows = (enc->height + 1) / 2;
    size_t expected = (size_t)enc->width * enc->height +
                      (size_t)enc->width * uv_src_rows;
    if (nv12_size < expected) {
        d->vaUnmapBuffer(d->dpy, enc->upload_image.buf);
        snprintf(err, err_len, "VA-API: NV12 buffer too short (%zu bytes required)", expected);
        return -1;
    }
    uint32_t y_src_size = (size_t)enc->width * enc->height;
    uint8_t *y_dst = dst + enc->upload_image.offsets[0];
    for (uint32_t y = 0; y < enc->aligned_h; y++) {
        uint32_t sy = y < enc->height ? y : enc->height - 1;
        uint8_t *row = y_dst + (size_t)y * enc->upload_image.pitches[0];
        const uint8_t *src = nv12 + (size_t)sy * enc->width;
        memcpy(row, src, enc->width);
        if (enc->aligned_w > enc->width) {
            memset(row + enc->width, src[enc->width - 1], enc->aligned_w - enc->width);
        }
    }
    uint8_t *uv_dst = dst + enc->upload_image.offsets[1];
    for (uint32_t y = 0; y < enc->aligned_h / 2; y++) {
        uint32_t sy = y < uv_src_rows ? y : uv_src_rows - 1;
        uint8_t *row = uv_dst + (size_t)y * enc->upload_image.pitches[1];
        const uint8_t *src = nv12 + y_src_size + (size_t)sy * enc->width;
        memcpy(row, src, enc->width);
        if (enc->aligned_w > enc->width) {
            memset(row + enc->width, src[enc->width - 1], enc->aligned_w - enc->width);
        }
    }
    d->vaUnmapBuffer(d->dpy, enc->upload_image.buf);
    VAStatus st = d->vaPutImage(d->dpy, surface, enc->upload_image.image_id,
                                0, 0, enc->aligned_w, enc->aligned_h,
                                0, 0, enc->aligned_w, enc->aligned_h);
    if (st != VA_STATUS_SUCCESS) {
        va_error("vaPutImage", st, err, err_len);
        return -1;
    }
    return 0;
}

int pws_va_encode(PwsVaEncoder *enc, const uint8_t *nv12, size_t nv12_size,
                  uint8_t **out_data, size_t *out_size, int *out_keyframe,
                  char *err, size_t err_len) {
    if (!enc || !out_data || !out_size) {
        snprintf(err, err_len, "VA-API: invalid encode arguments");
        return -1;
    }
    *out_data = NULL;
    *out_size = 0;
    PwsVaDisplay *d = enc->d;
    int keyframe = (enc->frame_count == 0) || enc->force_keyframe ||
                   (enc->intra_period > 0 && (enc->frame_count % (int32_t)enc->intra_period) == 0);
    enc->force_keyframe = 0;

    /* frame_num ограничен log2_max_frame_num_minus4=4 (8 бит, 0..255). */
    uint16_t frame_num = keyframe ? 0 : (uint16_t)((enc->frame_num + 1) & 0xffu);
    int32_t poc_full = keyframe ? 0 : (enc->poc + 1);
    uint16_t poc_lsb = (uint16_t)(poc_full & 0xff);
    if (keyframe) enc->idr_pic_id++;

    int input_idx = enc->input_next;
    enc->input_next = (enc->input_next + 1) % enc->input_count;
    VASurfaceID input_surface = enc->input_surfaces[input_idx];
    if (encode_upload(enc, input_surface, nv12, nv12_size, err, err_len) != 0) return -1;

    int recon_idx = 0;
    if (keyframe) {
        /* Новый IDR не может переиспользовать поверхность текущего reference. */
        for (int i = 0; i < enc->recon_count; i++) {
            int candidate = (enc->recon_next + i) % enc->recon_count;
            if (candidate != enc->ref_recon_index) { recon_idx = candidate; break; }
        }
    } else {
        for (int i = 0; i < enc->recon_count; i++) {
            int candidate = (enc->recon_next + i) % enc->recon_count;
            if (candidate != enc->ref_recon_index) { recon_idx = candidate; break; }
        }
    }
    enc->recon_next = (recon_idx + 1) % enc->recon_count;
    VASurfaceID recon_surface = enc->recon_surfaces[recon_idx];

    VABufferID buffers[24];
    int nb = 0;
    memset(buffers, 0, sizeof(buffers));

    VABufferID coded_buf = VA_INVALID_ID;
    size_t coded_max = (size_t)enc->aligned_w * enc->aligned_h * 3 / 2 + 65536;
    if ((size_t)enc->aligned_w * enc->aligned_h > 8u * 1024u * 1024u) coded_max += 1024u * 1024u;
    if (create_buffer(d, enc->context, VAEncCodedBufferType, (unsigned int)coded_max, 1, NULL, &coded_buf) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: failed to create coded buffer");
        return -1;
    }

    VAEncSequenceParameterBufferH264 seq;
    memset(&seq, 0, sizeof(seq));
    if (keyframe || !enc->sequence_sent) {
        seq.seq_parameter_set_id = 0;
        seq.level_idc = h264_level_for(enc->mb_w, enc->mb_h, enc->fps);
        seq.intra_period = enc->intra_period;
        seq.intra_idr_period = enc->intra_period;
        seq.ip_period = 1;
        seq.bits_per_second = enc->bitrate_bps;
        seq.max_num_ref_frames = 1;
        seq.picture_width_in_mbs = (uint16_t)enc->mb_w;
        seq.picture_height_in_mbs = (uint16_t)enc->mb_h;
        seq.seq_fields.bits.chroma_format_idc = 1;
        seq.seq_fields.bits.frame_mbs_only_flag = 1;
        seq.seq_fields.bits.direct_8x8_inference_flag = 1;
        seq.seq_fields.bits.log2_max_frame_num_minus4 = 4;
        seq.seq_fields.bits.pic_order_cnt_type = 0;
        seq.seq_fields.bits.log2_max_pic_order_cnt_lsb_minus4 = 4;
        seq.bit_depth_luma_minus8 = 0;
        seq.bit_depth_chroma_minus8 = 0;
        seq.frame_cropping_flag = (enc->aligned_w != enc->width || enc->aligned_h != enc->height);
        seq.frame_crop_left_offset = 0;
        seq.frame_crop_right_offset = (enc->aligned_w - enc->width) / 2;
        seq.frame_crop_top_offset = 0;
        seq.frame_crop_bottom_offset = (enc->aligned_h - enc->height) / 2;
        seq.vui_parameters_present_flag = 1;
        seq.vui_fields.bits.timing_info_present_flag = 1;
        seq.vui_fields.bits.bitstream_restriction_flag = 1;
        seq.vui_fields.bits.log2_max_mv_length_horizontal = 15;
        seq.vui_fields.bits.log2_max_mv_length_vertical = 15;
        seq.vui_fields.bits.fixed_frame_rate_flag = 1;
        seq.vui_fields.bits.low_delay_hrd_flag = 0;
        seq.vui_fields.bits.motion_vectors_over_pic_boundaries_flag = 1;
        seq.num_units_in_tick = 1;
        seq.time_scale = enc->fps * 2;
        VABufferID seq_buf;
        if (create_buffer(d, enc->context, VAEncSequenceParameterBufferType, sizeof(seq), 1, &seq, &seq_buf) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: sequence buffer not created");
            goto fail_buffers;
        }
        buffers[nb++] = seq_buf;
    }

    /* HRD и frame rate — глобальные параметры (при IDR). */
    if (keyframe || !enc->sequence_sent || enc->applied_bitrate != enc->bitrate_bps) {
        VAEncMiscParameterHRD hrd;
        memset(&hrd, 0, sizeof(hrd));
        hrd.buffer_size = enc->bitrate_bps / 2;
        hrd.initial_buffer_fullness = hrd.buffer_size / 4;
        uint8_t misc_hrd[sizeof(VAEncMiscParameterBuffer) + sizeof(hrd)];
        VAEncMiscParameterBuffer *m = (VAEncMiscParameterBuffer *)misc_hrd;
        m->type = VAEncMiscParameterTypeHRD;
        memcpy(m->data, &hrd, sizeof(hrd));
        VABufferID hrd_buf;
        if (create_buffer(d, enc->context, VAEncMiscParameterBufferType, sizeof(misc_hrd), 1, misc_hrd, &hrd_buf) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: HRD buffer not created");
            goto fail_buffers;
        }
        buffers[nb++] = hrd_buf;

        VAEncMiscParameterFrameRate fr;
        memset(&fr, 0, sizeof(fr));
        fr.framerate = enc->fps; /* denominator=1 в старших 16 битах = 0 */
        uint8_t misc_fr[sizeof(VAEncMiscParameterBuffer) + sizeof(fr)];
        m = (VAEncMiscParameterBuffer *)misc_fr;
        m->type = VAEncMiscParameterTypeFrameRate;
        memcpy(m->data, &fr, sizeof(fr));
        VABufferID fr_buf;
        if (create_buffer(d, enc->context, VAEncMiscParameterBufferType, sizeof(misc_fr), 1, misc_fr, &fr_buf) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: FrameRate buffer not created");
            goto fail_buffers;
        }
        buffers[nb++] = fr_buf;
    }

    if (keyframe || enc->applied_bitrate != enc->bitrate_bps) {
        VAEncMiscParameterRateControl rc;
        memset(&rc, 0, sizeof(rc));
        rc.bits_per_second = enc->bitrate_bps;
        rc.target_percentage = 100;
        rc.window_size = 1000;
        rc.initial_qp = 0;
        rc.min_qp = 0;
        /* 0 = без ограничения: под CBR на движении драйвер задирает QP до 51
           и картинка рассыпается; ограничиваем сверху, чтобы не мылилось. */
        rc.max_qp = 40;
        rc.basic_unit_size = 0;
        uint8_t misc_rc[sizeof(VAEncMiscParameterBuffer) + sizeof(rc)];
        VAEncMiscParameterBuffer *m = (VAEncMiscParameterBuffer *)misc_rc;
        m->type = VAEncMiscParameterTypeRateControl;
        memcpy(m->data, &rc, sizeof(rc));
        VABufferID rc_buf;
        if (create_buffer(d, enc->context, VAEncMiscParameterBufferType, sizeof(misc_rc), 1, misc_rc, &rc_buf) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: RateControl buffer not created");
            goto fail_buffers;
        }
        buffers[nb++] = rc_buf;
        enc->applied_bitrate = enc->bitrate_bps;
    }

    VAPictureH264 prev_ref;
    memset(&prev_ref, 0, sizeof(prev_ref));
    prev_ref.picture_id = VA_INVALID_SURFACE;
    prev_ref.flags = VA_PICTURE_H264_INVALID;
    if (!keyframe && enc->have_ref) {
        prev_ref.picture_id = enc->recon_surfaces[enc->ref_recon_index];
        prev_ref.frame_idx = enc->ref_frame_num;
        prev_ref.flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE;
        prev_ref.TopFieldOrderCnt = enc->ref_poc;
        prev_ref.BottomFieldOrderCnt = enc->ref_poc;
    }

    VAEncPictureParameterBufferH264 pic;
    memset(&pic, 0, sizeof(pic));
    pic.CurrPic.picture_id = recon_surface;
    pic.CurrPic.frame_idx = frame_num;
    pic.CurrPic.flags = 0;
    pic.CurrPic.TopFieldOrderCnt = poc_full;
    pic.CurrPic.BottomFieldOrderCnt = poc_full;
    for (int i = 0; i < 16; i++) {
        pic.ReferenceFrames[i].picture_id = VA_INVALID_SURFACE;
        pic.ReferenceFrames[i].flags = VA_PICTURE_H264_INVALID;
    }
    if (!keyframe && enc->have_ref) pic.ReferenceFrames[0] = prev_ref;
    pic.coded_buf = coded_buf;
    pic.pic_parameter_set_id = 0;
    pic.seq_parameter_set_id = 0;
    pic.frame_num = frame_num;
    pic.pic_init_qp = 26;
    pic.num_ref_idx_l0_active_minus1 = 0;
    pic.num_ref_idx_l1_active_minus1 = 0;
    pic.chroma_qp_index_offset = 0;
    pic.second_chroma_qp_index_offset = 0;
    pic.pic_fields.bits.idr_pic_flag = keyframe ? 1 : 0;
    pic.pic_fields.bits.reference_pic_flag = 1;
    pic.pic_fields.bits.entropy_coding_mode_flag = enc->entropy_coding;
    pic.pic_fields.bits.weighted_pred_flag = 0;
    pic.pic_fields.bits.weighted_bipred_idc = 0;
    pic.pic_fields.bits.constrained_intra_pred_flag = 0;
    pic.pic_fields.bits.transform_8x8_mode_flag = enc->transform_8x8;
    pic.pic_fields.bits.deblocking_filter_control_present_flag = 1;
    pic.pic_fields.bits.redundant_pic_cnt_present_flag = 0;
    pic.pic_fields.bits.pic_order_present_flag = 0;
    pic.pic_fields.bits.pic_scaling_matrix_present_flag = 0;
    VABufferID pic_buf;
    if (create_buffer(d, enc->context, VAEncPictureParameterBufferType, sizeof(pic), 1, &pic, &pic_buf) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: picture buffer not created");
        goto fail_buffers;
    }
    buffers[nb++] = pic_buf;

    if (keyframe || !enc->sequence_sent) {
        uint8_t combined[700];
        int combined_len = 0;
        if (enc->sps_len > 0) {
            memcpy(combined + combined_len, enc->sps, (size_t)enc->sps_len);
            combined_len += enc->sps_len;
        }
        if (enc->pps_len > 0) {
            memcpy(combined + combined_len, enc->pps, (size_t)enc->pps_len);
            combined_len += enc->pps_len;
        }
        VAEncPackedHeaderParameterBuffer ph;
        memset(&ph, 0, sizeof(ph));
        ph.type = VAEncPackedHeaderSequence;
        ph.bit_length = (uint32_t)combined_len * 8;
        ph.has_emulation_bytes = 1;
        VABufferID ph_param;
        if (create_buffer(d, enc->context, VAEncPackedHeaderParameterBufferType, sizeof(ph), 1, &ph, &ph_param) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: packed header param not created");
            goto fail_buffers;
        }
        buffers[nb++] = ph_param;
        VABufferID ph_data;
        if (create_buffer(d, enc->context, VAEncPackedHeaderDataBufferType, (unsigned int)combined_len, 1, combined, &ph_data) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: packed header data not created");
            goto fail_buffers;
        }
        buffers[nb++] = ph_data;
        enc->sequence_sent = 1;
    }

    VAEncSliceParameterBufferH264 slice;
    memset(&slice, 0, sizeof(slice));
    slice.macroblock_address = 0;
    slice.num_macroblocks = enc->mb_w * enc->mb_h;
    slice.macroblock_info = VA_INVALID_ID;
    /* Как FFmpeg VAAPI (sh->slice_type % 5): 2=I/IDR, 0=P. */
    slice.slice_type = keyframe ? 2 : 0;
    slice.pic_parameter_set_id = 0;
    slice.idr_pic_id = enc->idr_pic_id;
    slice.pic_order_cnt_lsb = poc_lsb;
    slice.direct_spatial_mv_pred_flag = 0;
    slice.num_ref_idx_l0_active_minus1 = 0;
    slice.num_ref_idx_l1_active_minus1 = 0;
    slice.cabac_init_idc = 0;
    slice.slice_qp_delta = 0;
    slice.disable_deblocking_filter_idc = 0;
    slice.slice_alpha_c0_offset_div2 = 0;
    slice.slice_beta_offset_div2 = 0;
    slice.luma_log2_weight_denom = 0;
    slice.chroma_log2_weight_denom = 0;
    for (int i = 0; i < 32; i++) {
        slice.RefPicList0[i].picture_id = VA_INVALID_SURFACE;
        slice.RefPicList0[i].flags = VA_PICTURE_H264_INVALID;
        slice.RefPicList1[i].picture_id = VA_INVALID_SURFACE;
        slice.RefPicList1[i].flags = VA_PICTURE_H264_INVALID;
    }
    if (!keyframe && enc->have_ref) slice.RefPicList0[0] = prev_ref;
    if (enc->packed_slice) {
        uint8_t hdr[128];
        int hdr_len = build_slice_header(hdr, sizeof(hdr), &slice, frame_num, poc_lsb,
                                         keyframe, enc->entropy_coding);
        if (hdr_len <= 0) {
            snprintf(err, err_len, "VA-API: failed to build packed slice header");
            goto fail_buffers;
        }
        VAEncPackedHeaderParameterBuffer ph_slice;
        memset(&ph_slice, 0, sizeof(ph_slice));
        ph_slice.type = VAEncPackedHeaderH264_Slice;
        ph_slice.bit_length = (uint32_t)hdr_len * 8;
        ph_slice.has_emulation_bytes = 1;
        VABufferID ph_slice_param = VA_INVALID_ID;
        if (create_buffer(d, enc->context, VAEncPackedHeaderParameterBufferType, sizeof(ph_slice), 1, &ph_slice, &ph_slice_param) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: packed slice header param not created");
            goto fail_buffers;
        }
        buffers[nb++] = ph_slice_param;
        VABufferID ph_slice_data = VA_INVALID_ID;
        if (create_buffer(d, enc->context, VAEncPackedHeaderDataBufferType, (unsigned int)hdr_len, 1, hdr, &ph_slice_data) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API: packed slice header data not created");
            goto fail_buffers;
        }
        buffers[nb++] = ph_slice_data;
    }
    VABufferID slice_buf;
    if (create_buffer(d, enc->context, VAEncSliceParameterBufferType, sizeof(slice), 1, &slice, &slice_buf) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: slice buffer not created");
        goto fail_buffers;
    }
    buffers[nb++] = slice_buf;

    if (d->vaBeginPicture(d->dpy, enc->context, input_surface) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: vaBeginPicture failed");
        goto fail_buffers;
    }
    if (d->vaRenderPicture(d->dpy, enc->context, buffers, nb) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: vaRenderPicture failed");
        d->vaEndPicture(d->dpy, enc->context);
        goto fail_buffers;
    }
    if (d->vaEndPicture(d->dpy, enc->context) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: vaEndPicture failed");
        goto fail_buffers;
    }
    if (d->vaSyncSurface(d->dpy, recon_surface) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API: vaSyncSurface failed");
        goto fail_buffers;
    }

    VACodedBufferSegment *seg = NULL;
    if (d->vaMapBuffer(d->dpy, coded_buf, (void **)&seg) != VA_STATUS_SUCCESS || !seg) {
        snprintf(err, err_len, "VA-API: failed to read coded buffer");
        goto fail_buffers;
    }
    size_t total = 0;
    for (VACodedBufferSegment *cur = seg; cur; cur = cur->next) total += cur->size;
    uint8_t *data = malloc(total ? total : 1);
    if (!data) {
        d->vaUnmapBuffer(d->dpy, coded_buf);
        snprintf(err, err_len, "out of memory for encoded frame");
        goto fail_buffers;
    }
    size_t offset = 0;
    for (VACodedBufferSegment *cur = seg; cur; cur = cur->next) {
        if (cur->buf && cur->size) {
            memcpy(data + offset, cur->buf, cur->size);
            offset += cur->size;
        }
    }
    d->vaUnmapBuffer(d->dpy, coded_buf);

    /* Синхронизация по recon-поверхности завершена: старый reference свободен. */
    if (enc->have_ref && enc->ref_recon_index >= 0 && enc->ref_recon_index != recon_idx) {
        /* ничего не требуется: поверхности пула переиспользуются */
    }
    enc->frame_num = frame_num;
    enc->poc = (uint32_t)poc_full;
    enc->have_ref = 1;
    enc->ref_recon_index = recon_idx;
    enc->ref_frame_num = frame_num;
    enc->ref_poc = poc_full;
    enc->frame_count++;

    *out_data = data;
    *out_size = offset;
    if (out_keyframe) *out_keyframe = keyframe;

    for (int i = 0; i < nb; i++) d->vaDestroyBuffer(d->dpy, buffers[i]);
    d->vaDestroyBuffer(d->dpy, coded_buf);
    return 0;

fail_buffers:
    for (int i = 0; i < nb; i++) {
        if (buffers[i] != VA_INVALID_ID) d->vaDestroyBuffer(d->dpy, buffers[i]);
    }
    if (coded_buf != VA_INVALID_ID) d->vaDestroyBuffer(d->dpy, coded_buf);
    return -1;
}

void pws_free(void *ptr) { free(ptr); }

/* ───────────────────── VA-API декодер ───────────────────── */

typedef struct PwsVaDecodeFrame {
    uint32_t width, height;
    uint32_t mb_width, mb_height;
    uint8_t profile_idc;
    uint8_t level_idc;
    uint8_t chroma_format_idc;
    uint8_t bit_depth_luma_minus8;
    uint8_t bit_depth_chroma_minus8;
    uint8_t frame_mbs_only_flag;
    uint8_t mb_adaptive_frame_field_flag;
    uint8_t direct_8x8_inference_flag;
    uint8_t log2_max_frame_num_minus4;
    uint8_t pic_order_cnt_type;
    uint8_t log2_max_pic_order_cnt_lsb_minus4;
    uint8_t delta_pic_order_always_zero_flag;
    uint8_t max_num_ref_frames;
    uint8_t entropy_coding_mode_flag;
    uint8_t weighted_pred_flag;
    uint8_t weighted_bipred_idc;
    uint8_t transform_8x8_mode_flag;
    uint8_t constrained_intra_pred_flag;
    uint8_t deblocking_filter_control_present_flag;
    uint8_t pic_order_present_flag;
    uint8_t redundant_pic_cnt_present_flag;
    int8_t pic_init_qp_minus26;
    int8_t pic_init_qs_minus26;
    int8_t chroma_qp_index_offset;
    int8_t second_chroma_qp_index_offset;
    uint8_t num_ref_idx_l0_default_active_minus1;
    uint8_t num_ref_idx_l1_default_active_minus1;
    uint8_t nal_ref_idc;
    uint8_t idr;
    uint32_t first_mb_in_slice;
    uint8_t slice_type;
    uint8_t pic_parameter_set_id;
    uint8_t seq_parameter_set_id;
    uint16_t frame_num;
    uint16_t idr_pic_id;
    uint16_t pic_order_cnt_lsb;
    int32_t delta_pic_order_cnt_bottom;
    int32_t delta_pic_order_cnt[2];
    uint8_t direct_spatial_mv_pred_flag;
    uint8_t num_ref_idx_active_override_flag;
    uint8_t num_ref_idx_l0_active_minus1;
    uint8_t num_ref_idx_l1_active_minus1;
    uint8_t cabac_init_idc;
    int8_t slice_qp_delta;
    uint8_t disable_deblocking_filter_idc;
    int8_t slice_alpha_c0_offset_div2;
    int8_t slice_beta_offset_div2;
    uint8_t luma_log2_weight_denom;
    uint8_t chroma_log2_weight_denom;
    uint32_t slice_data_bit_offset;
    const uint8_t *slice_data;
    uint32_t slice_data_size;
    int32_t poc;
    int32_t prev_ref_poc;
    uint16_t prev_ref_frame_num;
    int has_ref;
    int has_sps_pps;
    const uint8_t *sps_annexb;
    uint32_t sps_annexb_len;
    const uint8_t *pps_annexb;
    uint32_t pps_annexb_len;
} PwsVaDecodeFrame;

typedef struct PwsVaDecodedFrame {
    uint32_t width, height;
    uint32_t surface_id;
    int has_dmabuf;
    /* Дублированные fd всех объектов DMA-BUF (владелец — Rust) */
    int nfds;
    int fds[4];
    VADRMPRIMESurfaceDescriptor desc;
} PwsVaDecodedFrame;

typedef struct PwsVaDecoder {
    PwsVaDisplay *d;
    VAConfigID config;
    VAContextID context;
    uint32_t width, height;
    uint32_t mb_width, mb_height;
    int have_config;
    int have_sequence;
    uint8_t current_profile;
    VASurfaceID surfaces[PWS_MAX_SURFACES];
    int surface_count;
    int surface_busy[PWS_MAX_SURFACES];
    int surface_pinned_ref[PWS_MAX_SURFACES];
    int ref_index;
    int have_ref;
    uint32_t ref_frame_num;
    int32_t ref_poc;
    uint32_t ref_surface;
    uint32_t next_idr_id;
    /* Переиспользуемая NV12-картинка для скачивания кадра на CPU:
     * vaCreateImage/vaDestroyImage на каждый кадр стоят лишних миллисекунд. */
    VAImage download_image;
    int download_image_valid;
    uint32_t download_width;
    uint32_t download_height;
    /* Краткое описание последнего пути скачивания кадра (для диагностики). */
    char download_info[160];
} PwsVaDecoder;

static int decoder_surface_size(PwsVaDisplay *d, uint32_t mb_w, uint32_t mb_h, VASurfaceID *surfaces, int count) {
    VASurfaceAttrib attrs[1];
    memset(attrs, 0, sizeof(attrs));
    attrs[0].type = VASurfaceAttribPixelFormat;
    attrs[0].flags = VA_SURFACE_ATTRIB_SETTABLE;
    attrs[0].value.type = VAGenericValueTypeInteger;
    attrs[0].value.value.i = VA_FOURCC_NV12;
    return d->vaCreateSurfaces(d->dpy, VA_RT_FORMAT_YUV420, mb_w * 16, mb_h * 16, surfaces, count, attrs, 1) == VA_STATUS_SUCCESS ? 0 : -1;
}

PwsVaDecoder *pws_va_decoder_create(PwsVaDisplay *d, char *err, size_t err_len) {
    if (!d) { snprintf(err, err_len, "VA-API: display not opened"); return NULL; }
    PwsVaDecoder *dec = calloc(1, sizeof(*dec));
    if (!dec) { snprintf(err, err_len, "out of memory"); return NULL; }
    dec->d = d;
    dec->config = VA_INVALID_ID;
    dec->context = VA_INVALID_ID;
    dec->ref_index = -1;
    return dec;
}

static void decoder_release_context(PwsVaDecoder *dec) {
    PwsVaDisplay *d = dec->d;
    if (d && dec->download_image_valid) {
        d->vaDestroyImage(d->dpy, dec->download_image.image_id);
        memset(&dec->download_image, 0, sizeof(dec->download_image));
        dec->download_image_valid = 0;
    }
    if (d && dec->context != VA_INVALID_ID) d->vaDestroyContext(d->dpy, dec->context);
    if (d && dec->config != VA_INVALID_ID) d->vaDestroyConfig(d->dpy, dec->config);
    if (d && dec->surface_count > 0) d->vaDestroySurfaces(d->dpy, dec->surfaces, dec->surface_count);
    dec->context = VA_INVALID_ID;
    dec->config = VA_INVALID_ID;
    dec->surface_count = 0;
    dec->have_config = 0;
    dec->have_sequence = 0;
    dec->have_ref = 0;
    dec->ref_index = -1;
    memset(dec->surface_busy, 0, sizeof(dec->surface_busy));
}

void pws_va_decoder_destroy(PwsVaDecoder *dec) {
    if (!dec) return;
    decoder_release_context(dec);
    free(dec);
}

static int decoder_configure(PwsVaDecoder *dec, const PwsVaDecodeFrame *f, char *err, size_t err_len) {
    PwsVaDisplay *d = dec->d;
    decoder_release_context(dec);
    VAProfile profile = VAProfileH264High;
    if (f->profile_idc == 66) profile = VAProfileH264ConstrainedBaseline;
    else if (f->profile_idc == 77) profile = VAProfileH264Main;
    else if (f->profile_idc == 100) profile = VAProfileH264High;
    if (!profile_supported(d, profile)) {
        if (profile_supported(d, VAProfileH264High)) profile = VAProfileH264High;
        else if (profile_supported(d, VAProfileH264Main)) profile = VAProfileH264Main;
        else if (profile_supported(d, VAProfileH264ConstrainedBaseline)) profile = VAProfileH264ConstrainedBaseline;
        else {
            snprintf(err, err_len, "VA-API: H.264 VLD profile not supported (%s)", d->vendor);
            return -1;
        }
    }
    if (!query_entrypoint(d, profile, VAEntrypointVLD)) {
        snprintf(err, err_len, "VA-API: VAEntrypointVLD unavailable");
        return -1;
    }
    VAConfigID config = VA_INVALID_ID;
    VAStatus st = d->vaCreateConfig(d->dpy, profile, VAEntrypointVLD, NULL, 0, &config);
    if (st != VA_STATUS_SUCCESS) {
        va_error("vaCreateConfig(decode)", st, err, err_len);
        return -1;
    }
    dec->config = config;
    dec->width = f->width;
    dec->height = f->height;
    dec->mb_width = f->mb_width;
    dec->mb_height = f->mb_height;
    if (decoder_surface_size(d, f->mb_width, f->mb_height, dec->surfaces, PWS_MAX_SURFACES) != 0) {
        snprintf(err, err_len, "VA-API: failed to create decode surfaces");
        decoder_release_context(dec);
        return -1;
    }
    dec->surface_count = PWS_MAX_SURFACES;
    st = d->vaCreateContext(d->dpy, config, f->mb_width * 16, f->mb_height * 16,
                            VA_PROGRESSIVE, dec->surfaces, PWS_MAX_SURFACES, &dec->context);
    if (st != VA_STATUS_SUCCESS) {
        va_error("vaCreateContext(decode)", st, err, err_len);
        decoder_release_context(dec);
        return -1;
    }
    dec->have_config = 1;
    dec->have_sequence = 1;
    return 0;
}

int pws_va_decode_frame(PwsVaDecoder *dec, const PwsVaDecodeFrame *f, PwsVaDecodedFrame *out,
                        char *err, size_t err_len) {
    if (!dec || !f || !out) { snprintf(err, err_len, "VA-API: invalid decode arguments"); return -1; }
    memset(out, 0, sizeof(*out));
    PwsVaDisplay *d = dec->d;
    if (!dec->have_config || dec->width != f->width || dec->height != f->height ||
        dec->mb_width != f->mb_width || dec->mb_height != f->mb_height) {
        if (decoder_configure(dec, f, err, err_len) != 0) return -1;
    }

    int out_index = -1;
    for (int i = 0; i < dec->surface_count; i++) {
        if (!dec->surface_busy[i] && !(dec->have_ref && i == dec->ref_index)) {
            out_index = i;
            break;
        }
    }
    if (out_index < 0) {
        /* Все поверхности заняты: освобождаем самую старую не-reference. */
        for (int i = 0; i < dec->surface_count; i++) {
            if (!(dec->have_ref && i == dec->ref_index)) { out_index = i; break; }
        }
    }
    if (out_index < 0) {
        /* Крайний случай: переиспользуем reference (кадр всё равно потерян). */
        out_index = dec->ref_index >= 0 ? dec->ref_index : 0;
    }
    VASurfaceID surface = dec->surfaces[out_index];
    dec->surface_busy[out_index] = 1;

    /* IQ-матрица: в потоке scaling lists не передаются (PPS
     * pic_scaling_matrix_present_flag=0), поэтому по H.264 действуют
     * плоские матрицы по умолчанию (все элементы 16). FFmpeg VAAPI тоже
     * заполняет буфер derived-значениями из PPS. Нулевые матрицы Mesa
     * копирует в pipe_h264_pps, и VCN декодирует все остатки как нулевые —
     * кадр получается ровным серым 128/128/128. */
    VAIQMatrixBufferH264 iq;
    memset(&iq, 0, sizeof(iq));
    memset(iq.ScalingList4x4, 16, sizeof(iq.ScalingList4x4));
    memset(iq.ScalingList8x8, 16, sizeof(iq.ScalingList8x8));

    VAPictureParameterBufferH264 pic;
    memset(&pic, 0, sizeof(pic));
    pic.CurrPic.picture_id = surface;
    pic.CurrPic.frame_idx = f->frame_num;
    /* CurrPic — текущий кадр: reference-флаг обязателен для reference-кадров. */
    pic.CurrPic.flags = f->nal_ref_idc != 0 ? VA_PICTURE_H264_SHORT_TERM_REFERENCE : 0;
    pic.CurrPic.TopFieldOrderCnt = f->poc;
    pic.CurrPic.BottomFieldOrderCnt = f->poc;
    for (int i = 0; i < 16; i++) {
        pic.ReferenceFrames[i].picture_id = VA_INVALID_SURFACE;
        pic.ReferenceFrames[i].flags = VA_PICTURE_H264_INVALID;
    }
    if (!f->idr && dec->have_ref) {
        pic.ReferenceFrames[0].picture_id = dec->surfaces[dec->ref_index];
        pic.ReferenceFrames[0].frame_idx = dec->ref_frame_num;
        pic.ReferenceFrames[0].flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE;
        pic.ReferenceFrames[0].TopFieldOrderCnt = dec->ref_poc;
        pic.ReferenceFrames[0].BottomFieldOrderCnt = dec->ref_poc;
    }
    pic.picture_width_in_mbs_minus1 = (uint16_t)(f->mb_width - 1);
    pic.picture_height_in_mbs_minus1 = (uint16_t)(f->mb_height - 1);
    pic.bit_depth_luma_minus8 = f->bit_depth_luma_minus8;
    pic.bit_depth_chroma_minus8 = f->bit_depth_chroma_minus8;
    pic.num_ref_frames = f->max_num_ref_frames;
    pic.seq_fields.bits.chroma_format_idc = f->chroma_format_idc;
    pic.seq_fields.bits.frame_mbs_only_flag = f->frame_mbs_only_flag;
    pic.seq_fields.bits.mb_adaptive_frame_field_flag = f->mb_adaptive_frame_field_flag;
    pic.seq_fields.bits.direct_8x8_inference_flag = f->direct_8x8_inference_flag;
    pic.seq_fields.bits.MinLumaBiPredSize8x8 = f->level_idc >= 31;
    pic.seq_fields.bits.log2_max_frame_num_minus4 = f->log2_max_frame_num_minus4;
    pic.seq_fields.bits.pic_order_cnt_type = f->pic_order_cnt_type;
    pic.seq_fields.bits.log2_max_pic_order_cnt_lsb_minus4 = f->log2_max_pic_order_cnt_lsb_minus4;
    pic.seq_fields.bits.delta_pic_order_always_zero_flag = f->delta_pic_order_always_zero_flag;
    pic.pic_init_qp_minus26 = f->pic_init_qp_minus26;
    pic.pic_init_qs_minus26 = f->pic_init_qs_minus26;
    pic.chroma_qp_index_offset = f->chroma_qp_index_offset;
    pic.second_chroma_qp_index_offset = f->second_chroma_qp_index_offset;
    pic.pic_fields.bits.entropy_coding_mode_flag = f->entropy_coding_mode_flag;
    pic.pic_fields.bits.weighted_pred_flag = f->weighted_pred_flag;
    pic.pic_fields.bits.weighted_bipred_idc = f->weighted_bipred_idc;
    pic.pic_fields.bits.transform_8x8_mode_flag = f->transform_8x8_mode_flag;
    pic.pic_fields.bits.field_pic_flag = 0;
    pic.pic_fields.bits.constrained_intra_pred_flag = f->constrained_intra_pred_flag;
    pic.pic_fields.bits.pic_order_present_flag = f->pic_order_present_flag;
    pic.pic_fields.bits.deblocking_filter_control_present_flag = f->deblocking_filter_control_present_flag;
    pic.pic_fields.bits.redundant_pic_cnt_present_flag = f->redundant_pic_cnt_present_flag;
    pic.pic_fields.bits.reference_pic_flag = f->nal_ref_idc != 0;
    pic.frame_num = f->frame_num;

    VASliceParameterBufferH264 slice;
    memset(&slice, 0, sizeof(slice));
    slice.slice_data_size = f->slice_data_size;
    slice.slice_data_offset = 0;
    slice.slice_data_flag = VA_SLICE_DATA_FLAG_ALL;
    slice.slice_data_bit_offset = (uint16_t)f->slice_data_bit_offset;
    slice.first_mb_in_slice = (uint16_t)f->first_mb_in_slice;
    slice.slice_type = f->slice_type;
    slice.direct_spatial_mv_pred_flag = f->direct_spatial_mv_pred_flag;
    slice.num_ref_idx_l0_active_minus1 = f->num_ref_idx_l0_active_minus1;
    slice.num_ref_idx_l1_active_minus1 = f->num_ref_idx_l1_active_minus1;
    slice.cabac_init_idc = f->cabac_init_idc;
    slice.slice_qp_delta = f->slice_qp_delta;
    slice.disable_deblocking_filter_idc = f->disable_deblocking_filter_idc;
    slice.slice_alpha_c0_offset_div2 = f->slice_alpha_c0_offset_div2;
    slice.slice_beta_offset_div2 = f->slice_beta_offset_div2;
    slice.luma_log2_weight_denom = f->luma_log2_weight_denom;
    slice.chroma_log2_weight_denom = f->chroma_log2_weight_denom;
    for (int i = 0; i < 32; i++) {
        slice.RefPicList0[i].picture_id = VA_INVALID_SURFACE;
        slice.RefPicList0[i].flags = VA_PICTURE_H264_INVALID;
        slice.RefPicList1[i].picture_id = VA_INVALID_SURFACE;
        slice.RefPicList1[i].flags = VA_PICTURE_H264_INVALID;
    }
    if (!f->idr && f->slice_type != 2 && f->slice_type != 4 && dec->have_ref) {
        slice.RefPicList0[0].picture_id = dec->surfaces[dec->ref_index];
        slice.RefPicList0[0].frame_idx = dec->ref_frame_num;
        slice.RefPicList0[0].flags = VA_PICTURE_H264_SHORT_TERM_REFERENCE;
        slice.RefPicList0[0].TopFieldOrderCnt = dec->ref_poc;
        slice.RefPicList0[0].BottomFieldOrderCnt = dec->ref_poc;
    }

    VABufferID buffers[8];
    int nb = 0;
    VABufferID pic_buf, iq_buf, slice_param_buf, slice_data_buf;
    if (create_buffer(d, dec->context, VAPictureParameterBufferType, sizeof(pic), 1, &pic, &pic_buf) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API decode: picture param buffer not created");
        dec->surface_busy[out_index] = 0;
        return -1;
    }
    buffers[nb++] = pic_buf;
    if (create_buffer(d, dec->context, VAIQMatrixBufferType, sizeof(iq), 1, &iq, &iq_buf) != VA_STATUS_SUCCESS) {
        snprintf(err, err_len, "VA-API decode: IQ buffer not created");
        d->vaDestroyBuffer(d->dpy, pic_buf);
        dec->surface_busy[out_index] = 0;
        return -1;
    }
    buffers[nb++] = iq_buf;
    if (f->slice_data && f->slice_data_size > 0) {
        if (create_buffer(d, dec->context, VASliceParameterBufferType, sizeof(slice), 1, &slice, &slice_param_buf) != VA_STATUS_SUCCESS ||
            create_buffer(d, dec->context, VASliceDataBufferType, f->slice_data_size, 1, f->slice_data, &slice_data_buf) != VA_STATUS_SUCCESS) {
            snprintf(err, err_len, "VA-API decode: slice buffer not created");
            for (int i = 0; i < nb; i++) d->vaDestroyBuffer(d->dpy, buffers[i]);
            dec->surface_busy[out_index] = 0;
            return -1;
        }
        buffers[nb++] = slice_param_buf;
        buffers[nb++] = slice_data_buf;
    }

    VAStatus st = d->vaBeginPicture(d->dpy, dec->context, surface);
    if (st == VA_STATUS_SUCCESS) st = d->vaRenderPicture(d->dpy, dec->context, buffers, nb);
    if (st == VA_STATUS_SUCCESS) st = d->vaEndPicture(d->dpy, dec->context);
    for (int i = 0; i < nb; i++) d->vaDestroyBuffer(d->dpy, buffers[i]);
    if (st != VA_STATUS_SUCCESS) {
        va_error("VA-API decode picture", st, err, err_len);
        dec->surface_busy[out_index] = 0;
        return -1;
    }
    st = d->vaSyncSurface(d->dpy, surface);
    if (st != VA_STATUS_SUCCESS) {
        va_error("VA-API decode sync", st, err, err_len);
        dec->surface_busy[out_index] = 0;
        return -1;
    }
    /* После vaSyncSurface поверхность готова; VASurfaceRendering (0x1)
     * означала бы незавершённый рендер. */
    VASurfaceStatus surf_status = 0;
    if (d->vaQuerySurfaceStatus) {
        if (d->vaQuerySurfaceStatus(d->dpy, surface, &surf_status) == VA_STATUS_SUCCESS) {
            if (surf_status & 0x1) {
                snprintf(err, err_len, "VA-API decode: surface still rendering (%u)", (unsigned)surf_status);
                dec->surface_busy[out_index] = 0;
                return -1;
            }
        }
    }

    /* Новый reference/IDR вытесняет старый: освобождаем его busy-флаг,
     * иначе пул из 8 поверхностей «утекал» бы по слоту на каждый кадр. */
    if (f->idr || f->nal_ref_idc != 0) {
        if (dec->have_ref && dec->ref_index >= 0) {
            dec->surface_busy[dec->ref_index] = 0;
            dec->surface_pinned_ref[dec->ref_index] = 0;
        }
    }
    if (f->idr) {
        dec->have_ref = 0;
        dec->ref_index = -1;
    }
    if (f->nal_ref_idc != 0) {
        dec->have_ref = 1;
        dec->ref_index = out_index;
        dec->ref_frame_num = f->frame_num;
        dec->ref_poc = f->poc;
        dec->surface_busy[out_index] = 1;
        dec->surface_pinned_ref[out_index] = 1;
    }

    out->width = dec->width;
    out->height = dec->height;
    out->surface_id = surface;
    /* Клиент забирает кадр через pws_va_decoder_download (CPU NV12), поэтому
     * экспорт DMA-BUF здесь был бы холостой работой: файлы сразу закрывались. */
    out->has_dmabuf = 0;
    out->nfds = 0;
    return 0;
}

int pws_va_decoder_download(PwsVaDecoder *dec, uint32_t surface_id, uint8_t *dst, size_t dst_cap,
                            size_t *out_size, uint32_t *out_stride, char *err, size_t err_len) {
    if (!dec || !dec->d) return -1;
    PwsVaDisplay *d = dec->d;
    VASurfaceID surface = surface_id;
    VAImage img;
    memset(&img, 0, sizeof(img));
    /* Быстрый путь: vaDeriveImage позволяет читать поверхность без копии.
     * Если драйвер её не отдаёт (тайловые поверхности), копируем через
     * переиспользуемую NV12-картинку — vaCreateImage на каждый кадр дорог. */
    int derived = 0;
    VAStatus st = d->vaDeriveImage(d->dpy, surface, &img);
    if (st == VA_STATUS_SUCCESS) {
        derived = 1;
    } else {
        memset(&img, 0, sizeof(img));
        if (!dec->download_image_valid ||
            dec->download_width != dec->width || dec->download_height != dec->height) {
            if (dec->download_image_valid) {
                d->vaDestroyImage(d->dpy, dec->download_image.image_id);
                memset(&dec->download_image, 0, sizeof(dec->download_image));
                dec->download_image_valid = 0;
            }
            VAImageFormat fmt;
            memset(&fmt, 0, sizeof(fmt));
            fmt.fourcc = VA_FOURCC_NV12;
            fmt.byte_order = VA_LSB_FIRST;
            fmt.bits_per_pixel = 12;
            if (d->vaCreateImage(d->dpy, &fmt, dec->width, dec->height, &dec->download_image) != VA_STATUS_SUCCESS) {
                snprintf(err, err_len, "VA-API: vaCreateImage(NV12) failed");
                return -1;
            }
            dec->download_image_valid = 1;
            dec->download_width = dec->width;
            dec->download_height = dec->height;
        }
        img = dec->download_image;
        st = d->vaGetImage(d->dpy, surface, 0, 0, dec->width, dec->height, img.image_id);
        if (st != VA_STATUS_SUCCESS) {
            va_error("VA-API: vaGetImage(NV12)", st, err, err_len);
            return -1;
        }
    }
    void *mapped = NULL;
    st = d->vaMapBuffer(d->dpy, img.buf, &mapped);
    if (st != VA_STATUS_SUCCESS || !mapped) {
        va_error("VA-API: vaMapBuffer(image)", st, err, err_len);
        if (derived) d->vaDestroyImage(d->dpy, img.image_id);
        return -1;
    }
    uint32_t pitch = img.pitches[0];
    uint32_t uv_pitch = img.num_planes > 1 ? img.pitches[1] : img.pitches[0];
    snprintf(dec->download_info, sizeof(dec->download_info),
             "path=%s planes=%u pitch0=%u pitch1=%u off0=%u off1=%u",
             derived ? "derive" : "getimage", (unsigned)img.num_planes,
             (unsigned)img.pitches[0], (unsigned)img.pitches[1],
             (unsigned)img.offsets[0], (unsigned)img.offsets[1]);
    uint32_t y_size = pitch * dec->height;
    uint32_t uv_rows = (dec->height + 1) / 2;
    uint32_t uv_size = uv_pitch * uv_rows;
    if (dst_cap < (size_t)y_size + uv_size) {
        d->vaUnmapBuffer(d->dpy, img.buf);
        if (derived) d->vaDestroyImage(d->dpy, img.image_id);
        snprintf(err, err_len, "VA-API: download buffer too small (%zu < %u)", dst_cap, (unsigned)(y_size + uv_size));
        return -1;
    }
    const uint8_t *base = (const uint8_t *)mapped;
    memcpy(dst, base + img.offsets[0], y_size);
    const uint8_t *uv = base + img.offsets[1];
    memcpy(dst + y_size, uv, uv_size);
    *out_size = (size_t)y_size + uv_size;
    *out_stride = pitch;
    d->vaUnmapBuffer(d->dpy, img.buf);
    if (derived) d->vaDestroyImage(d->dpy, img.image_id);
    return 0;
}

const char *pws_va_decoder_download_info(PwsVaDecoder *dec) {
    if (!dec || dec->download_info[0] == '\0') return NULL;
    return dec->download_info;
}

void pws_va_decoder_release_frame(PwsVaDecoder *dec, uint32_t surface_id) {
    if (!dec) return;
    for (int i = 0; i < dec->surface_count; i++) {
        if (dec->surfaces[i] == surface_id) {
            if (!(dec->have_ref && i == dec->ref_index)) dec->surface_busy[i] = 0;
            break;
        }
    }
}

void pws_va_decoded_close_fds(PwsVaDecodedFrame *f) {
    if (!f) return;
    for (int i = 0; i < f->nfds; i++) {
        if (f->fds[i] >= 0) close(f->fds[i]);
        f->fds[i] = -1;
    }
    f->nfds = 0;
    f->has_dmabuf = 0;
}

int pws_va_decoder_available(PwsVaDisplay *d) {
    if (!d) return 0;
    const VAProfile p[] = {VAProfileH264High, VAProfileH264Main, VAProfileH264ConstrainedBaseline};
    return has_codec(d, p, 3, VAEntrypointVLD);
}
