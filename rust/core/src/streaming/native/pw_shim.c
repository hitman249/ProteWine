/*
 * Небольшой C-мост к PipeWire: захват видео (ScreenCast/portal stream) и
 * захват системного звука (sink monitor). libpipewire-0.3.so.0 загружается
 * через dlopen в рантайме; заголовки PipeWire/SPA нужны только для типов и
 * inline-конструкторов SPA-подов.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <pipewire/pipewire.h>
#include <spa/param/video/raw.h>
#include <spa/param/video/raw-utils.h>
#include <spa/param/audio/raw.h>
#include <spa/param/audio/raw-utils.h>
#include <spa/param/buffers.h>
#include <spa/buffer/meta.h>
#include <spa/pod/builder.h>
#include <spa/buffer/buffer.h>

typedef void (*pws_pw_video_frame_cb)(void *user, const uint8_t *data, uint32_t size,
                                      uint32_t width, uint32_t height, uint32_t stride,
                                      uint32_t fourcc, int fd, uint32_t offset, uint64_t modifier);
typedef void (*pws_pw_audio_frame_cb)(void *user, const float *samples, uint32_t frames,
                                      uint32_t channels, uint32_t rate);

typedef struct PwApi {
    void *lib;
    void (*init)(int *argc, char ***argv);
    struct pw_thread_loop *(*thread_loop_new)(const char *name, const struct spa_dict *props);
    struct pw_loop *(*thread_loop_get_loop)(struct pw_thread_loop *loop);
    int (*thread_loop_start)(struct pw_thread_loop *loop);
    void (*thread_loop_stop)(struct pw_thread_loop *loop);
    void (*thread_loop_lock)(struct pw_thread_loop *loop);
    void (*thread_loop_unlock)(struct pw_thread_loop *loop);
    void (*thread_loop_destroy)(struct pw_thread_loop *loop);
    struct pw_context *(*context_new)(struct pw_loop *main_loop, struct pw_properties *props, size_t user_data_size);
    void (*context_destroy)(struct pw_context *context);
    struct pw_core *(*context_connect_fd)(struct pw_context *context, int fd,
                                          struct pw_properties *properties, size_t user_data_size);
    void (*core_disconnect)(struct pw_core *core);
    struct pw_properties *(*properties_new_string)(const char *object);
    void (*properties_free)(struct pw_properties *properties);
    struct pw_stream *(*stream_new)(struct pw_core *core, const char *name, struct pw_properties *props);
    struct pw_stream *(*stream_new_simple)(struct pw_loop *loop, const char *name,
                                           struct pw_properties *props,
                                           const struct pw_stream_events *events, void *data);
    void (*stream_destroy)(struct pw_stream *stream);
    void (*stream_add_listener)(struct pw_stream *stream, struct spa_hook *listener,
                                const struct pw_stream_events *events, void *data);
    int (*stream_connect)(struct pw_stream *stream, enum pw_direction direction, uint32_t target_id,
                          enum pw_stream_flags flags, const struct spa_pod **params, uint32_t n_params);
    struct pw_buffer *(*stream_dequeue_buffer)(struct pw_stream *stream);
    int (*stream_queue_buffer)(struct pw_stream *stream, struct pw_buffer *buffer);
    const char *(*stream_state_as_string)(enum pw_stream_state state);
} PwApi;

static PwApi g_pw;
static int g_pw_loaded = 0;

#define PW_LOAD(api, field, name) \
    do { \
        *(void **)(&(api)->field) = dlsym((api)->lib, name); \
        if (!(api)->field) { \
            fprintf(stderr, "[pw_shim] symbol %s not found\n", name); \
            return -1; \
        } \
    } while (0)

static int pw_api_ensure(void) {
    if (g_pw_loaded) return g_pw.lib ? 0 : -1;
    g_pw_loaded = 1;
    memset(&g_pw, 0, sizeof(g_pw));
    g_pw.lib = dlopen("libpipewire-0.3.so.0", RTLD_LAZY | RTLD_LOCAL);
    if (!g_pw.lib) return -1;
    PW_LOAD(&g_pw, init, "pw_init");
    PW_LOAD(&g_pw, thread_loop_new, "pw_thread_loop_new");
    PW_LOAD(&g_pw, thread_loop_get_loop, "pw_thread_loop_get_loop");
    PW_LOAD(&g_pw, thread_loop_start, "pw_thread_loop_start");
    PW_LOAD(&g_pw, thread_loop_stop, "pw_thread_loop_stop");
    PW_LOAD(&g_pw, thread_loop_lock, "pw_thread_loop_lock");
    PW_LOAD(&g_pw, thread_loop_unlock, "pw_thread_loop_unlock");
    PW_LOAD(&g_pw, thread_loop_destroy, "pw_thread_loop_destroy");
    PW_LOAD(&g_pw, context_new, "pw_context_new");
    PW_LOAD(&g_pw, context_destroy, "pw_context_destroy");
    PW_LOAD(&g_pw, context_connect_fd, "pw_context_connect_fd");
    PW_LOAD(&g_pw, core_disconnect, "pw_core_disconnect");
    PW_LOAD(&g_pw, properties_new_string, "pw_properties_new_string");
    PW_LOAD(&g_pw, properties_free, "pw_properties_free");
    PW_LOAD(&g_pw, stream_new, "pw_stream_new");
    PW_LOAD(&g_pw, stream_new_simple, "pw_stream_new_simple");
    PW_LOAD(&g_pw, stream_destroy, "pw_stream_destroy");
    PW_LOAD(&g_pw, stream_add_listener, "pw_stream_add_listener");
    PW_LOAD(&g_pw, stream_connect, "pw_stream_connect");
    PW_LOAD(&g_pw, stream_dequeue_buffer, "pw_stream_dequeue_buffer");
    PW_LOAD(&g_pw, stream_queue_buffer, "pw_stream_queue_buffer");
    PW_LOAD(&g_pw, stream_state_as_string, "pw_stream_state_as_string");

    int argc = 0;
    char **argv = NULL;
    g_pw.init(&argc, &argv);
    return 0;
}

static void copy_error(char *dst, size_t dst_len, const char *text) {
    if (!dst || dst_len == 0) return;
    if (!text) text = "";
    snprintf(dst, dst_len, "%s", text);
}

/* ───────────────────────── Видео-захват ───────────────────────── */

typedef struct PwsPwVideo {
    struct pw_thread_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_hook listener;
    int uses_simple;
    int failed;
    char error[512];
    uint32_t requested_width;
    uint32_t requested_height;
    uint32_t requested_fps;
    int try_dmabuf;
    struct spa_video_info_raw info;
    int have_info;
    uint32_t node_id;
    void *user;
    pws_pw_video_frame_cb callback;
} PwsPwVideo;

static const char *video_format_fourcc(enum spa_video_format format) {
    switch (format) {
    case SPA_VIDEO_FORMAT_RGBx:
        return "rgbx";
    default:
        return "bgrx";
    }
}

static void video_state_changed(void *data, enum pw_stream_state old,
                                enum pw_stream_state state, const char *error) {
    (void) old;
    PwsPwVideo *v = data;
    if (state == PW_STREAM_STATE_ERROR) {
        v->failed = 1;
        copy_error(v->error, sizeof(v->error), error ? error : "PipeWire video stream error");
    } else if (state == PW_STREAM_STATE_UNCONNECTED && old != PW_STREAM_STATE_ERROR) {
        /* нормальное завершение */
    }
}

static void video_param_changed(void *data, uint32_t id, const struct spa_pod *param) {
    PwsPwVideo *v = data;
    if (id != SPA_PARAM_Format || param == NULL) return;
    struct spa_video_info_raw parsed;
    memset(&parsed, 0, sizeof(parsed));
    if (spa_format_video_raw_parse(param, &parsed) == 0) {
        v->info = parsed;
        v->have_info = 1;
    }
}

static void video_process(void *data) {
    PwsPwVideo *v = data;
    struct pw_buffer *last = NULL;
    struct pw_buffer *current;
    while ((current = g_pw.stream_dequeue_buffer(v->stream)) != NULL) {
        if (last) g_pw.stream_queue_buffer(v->stream, last);
        last = current;
    }
    if (!last) return;
    struct spa_buffer *buf = last->buffer;
    if (buf && buf->n_datas > 0) {
        struct spa_data *d = &buf->datas[0];
        struct spa_chunk *chunk = d->chunk;
        uint32_t width = v->have_info ? v->info.size.width : v->requested_width;
        uint32_t height = v->have_info ? v->info.size.height : v->requested_height;
        uint32_t stride = chunk ? (uint32_t) chunk->stride : width * 4;
        uint32_t offset = chunk ? chunk->offset : 0;
        uint32_t size = (chunk && chunk->size > chunk->offset) ? chunk->size - chunk->offset : 0;
        uint32_t fourcc = 0; /* 0=BGRx, 1=RGBx для CPU; DRM fourcc для DMA-BUF */
        enum spa_video_format fmt = v->have_info ? v->info.format : SPA_VIDEO_FORMAT_BGRx;
        /* KWin (xdg-desktop-portal-kde) отдаёт BGRA/RGBA не реже, чем BGRx/RGBx:
         * layout тот же (4 байта на пиксель), альфа-канал просто игнорируем. */
        int is_rgbx = 0;
        switch (fmt) {
        case SPA_VIDEO_FORMAT_BGRx:
        case SPA_VIDEO_FORMAT_BGRA:
            is_rgbx = 0;
            break;
        case SPA_VIDEO_FORMAT_RGBx:
        case SPA_VIDEO_FORMAT_RGBA:
            is_rgbx = 1;
            break;
        default:
            v->failed = 1;
            copy_error(v->error, sizeof(v->error), "PipeWire video: unsupported frame format");
            g_pw.stream_queue_buffer(v->stream, last);
            return;
        }
        if (d->type == SPA_DATA_DmaBuf && d->fd >= 0) {
            fourcc = is_rgbx ? 0x34324258u : 0x34325258u;
            uint64_t modifier = v->have_info ? v->info.modifier : 0;
            if (v->callback) v->callback(v->user, NULL, 0, width, height, stride, fourcc,
                                         d->fd, offset, modifier);
        } else if (d->data != NULL && size > 0) {
            fourcc = is_rgbx ? 1u : 0u;
            if (v->callback) v->callback(v->user,
                ((const uint8_t *) d->data) + offset, size, width, height, stride, fourcc,
                -1, 0, 0);
        }
    }
    g_pw.stream_queue_buffer(v->stream, last);
}

static const struct pw_stream_events video_events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = video_state_changed,
    .param_changed = video_param_changed,
    .process = video_process,
};

void *pws_pw_video_start(int remote_fd, uint32_t node_id, uint32_t width, uint32_t height,
                         uint32_t fps, int try_dmabuf, pws_pw_video_frame_cb callback,
                         void *user, char *error, size_t error_len) {
    if (pw_api_ensure() != 0) {
        copy_error(error, error_len, "libpipewire-0.3.so.0 unavailable");
        return NULL;
    }
    PwsPwVideo *v = calloc(1, sizeof(PwsPwVideo));
    if (!v) {
        copy_error(error, error_len, "out of memory for PipeWire video");
        return NULL;
    }
    v->requested_width = width;
    v->requested_height = height;
    v->requested_fps = fps;
    v->try_dmabuf = try_dmabuf;
    v->node_id = node_id;
    v->user = user;
    v->callback = callback;
    v->info.format = SPA_VIDEO_FORMAT_BGRx;
    v->info.size.width = width;
    v->info.size.height = height;
    v->info.framerate.num = fps;
    v->info.framerate.denom = 1;

    v->loop = g_pw.thread_loop_new("pw-stream-video", NULL);
    if (!v->loop) {
        copy_error(error, error_len, "pw_thread_loop_new failed");
        free(v);
        return NULL;
    }
    g_pw.thread_loop_lock(v->loop);
    g_pw.thread_loop_start(v->loop);

    char props_text[256];
    snprintf(props_text, sizeof(props_text),
             "media.type=Video media.category=Capture media.role=Screen "
             "node.name=ProteWine-Stream-Video node.dont-reconnect=true");
    struct pw_properties *props = g_pw.properties_new_string(props_text);
    if (!props) {
        copy_error(error, error_len, "pw_properties_new_string failed");
        g_pw.thread_loop_unlock(v->loop);
        g_pw.thread_loop_stop(v->loop);
        g_pw.thread_loop_destroy(v->loop);
        free(v);
        return NULL;
    }
    if (remote_fd >= 0) {
        v->context = g_pw.context_new(g_pw.thread_loop_get_loop(v->loop), NULL, 0);
        if (!v->context) {
            copy_error(error, error_len, "pw_context_new failed");
            g_pw.properties_free(props);
            g_pw.thread_loop_unlock(v->loop);
            g_pw.thread_loop_stop(v->loop);
            g_pw.thread_loop_destroy(v->loop);
            free(v);
            return NULL;
        }
        /* Дублируем fd: оригинал остаётся у вызывающего portal, а
         * pw_context_connect_fd владеет копией (закрывает при destroy).
         * Это исключает double-close при ошибках/остановке потока. */
        int connect_fd = dup(remote_fd);
        if (connect_fd < 0) {
            copy_error(error, error_len, "dup(portal fd) failed");
            g_pw.context_destroy(v->context);
            g_pw.properties_free(props);
            g_pw.thread_loop_unlock(v->loop);
            g_pw.thread_loop_stop(v->loop);
            g_pw.thread_loop_destroy(v->loop);
            free(v);
            return NULL;
        }
        v->core = g_pw.context_connect_fd(v->context, connect_fd, NULL, 0);
        if (!v->core) {
            copy_error(error, error_len, "pw_context_connect_fd failed");
            g_pw.context_destroy(v->context);
            g_pw.properties_free(props);
            g_pw.thread_loop_unlock(v->loop);
            g_pw.thread_loop_stop(v->loop);
            g_pw.thread_loop_destroy(v->loop);
            free(v);
            return NULL;
        }
        v->stream = g_pw.stream_new(v->core, "ProteWine Stream Video", props);
        v->uses_simple = 0;
    } else {
        v->stream = g_pw.stream_new_simple(g_pw.thread_loop_get_loop(v->loop),
            "ProteWine Stream Video", props, &video_events, v);
        v->uses_simple = 1;
    }
    if (!v->stream) {
        copy_error(error, error_len, "pw_stream_new failed");
        if (v->core) g_pw.core_disconnect(v->core);
        if (v->context) g_pw.context_destroy(v->context);
        g_pw.thread_loop_unlock(v->loop);
        g_pw.thread_loop_stop(v->loop);
        g_pw.thread_loop_destroy(v->loop);
        free(v);
        return NULL;
    }
    if (!v->uses_simple) {
        /* pw_stream_new_simple() регистрирует listener сам: повторная
         * регистрация давала двойной вызов колбэков. */
        g_pw.stream_add_listener(v->stream, &v->listener, &video_events, v);
    }

    uint8_t params_buffer[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(params_buffer, sizeof(params_buffer));
    const struct spa_pod *params[3];
    uint32_t n_params = 0;

    /* EnumFormat строим с choice-значениями: KWin/portal объявляет
     * framerate фиксированным 0/1 (поток по damage-событиям) и size как
     * range(defaultSize, defaultSize, defaultSize). Если попросить
     * фиксированный 60/1, пересечение форматов пустое и PipeWire отвечает
     * -22 «no more input formats». Поэтому перечисляем форматы, а размер и
     * частоту задаём диапазонами. */
    struct spa_rectangle size_def = SPA_RECTANGLE(width, height);
    struct spa_rectangle size_min = SPA_RECTANGLE(1, 1);
    struct spa_rectangle size_max = SPA_RECTANGLE(16384, 16384);
    struct spa_fraction fr_def = SPA_FRACTION(fps ? fps : 60, 1);
    struct spa_fraction fr_min = SPA_FRACTION(0, 1);
    struct spa_fraction fr_max = SPA_FRACTION(240, 1);
    struct spa_pod_frame fmt_frame;
    spa_pod_builder_push_object(&b, &fmt_frame, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
    spa_pod_builder_add(&b,
        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
        SPA_FORMAT_VIDEO_format, SPA_POD_CHOICE_ENUM_Id(5,
            SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_BGRA,
            SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_RGBA),
        SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(&size_def, &size_min, &size_max),
        SPA_FORMAT_VIDEO_framerate, SPA_POD_CHOICE_RANGE_Fraction(&fr_def, &fr_min, &fr_max),
        0);
    params[n_params++] = spa_pod_builder_pop(&b, &fmt_frame);

    uint32_t data_types = (1u << SPA_DATA_MemFd) | (1u << SPA_DATA_MemPtr);
    if (try_dmabuf) data_types |= (1u << SPA_DATA_DmaBuf);
    params[n_params++] = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_buffers, SPA_POD_CHOICE_RANGE_Int(8, 2, 16),
        SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int(data_types));
    params[n_params++] = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
        SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
        SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)));

    enum pw_stream_flags flags = PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS;
    uint32_t target = (remote_fd >= 0) ? node_id : PW_ID_ANY;
    int res = g_pw.stream_connect(v->stream, PW_DIRECTION_INPUT, target, flags, params, n_params);
    if (res < 0) {
        snprintf(v->error, sizeof(v->error), "pw_stream_connect: %s", strerror(-res));
        copy_error(error, error_len, v->error);
        g_pw.stream_destroy(v->stream);
        if (!v->uses_simple) {
            if (v->core) g_pw.core_disconnect(v->core);
            if (v->context) g_pw.context_destroy(v->context);
        }
        g_pw.thread_loop_unlock(v->loop);
        g_pw.thread_loop_stop(v->loop);
        g_pw.thread_loop_destroy(v->loop);
        free(v);
        return NULL;
    }
    g_pw.thread_loop_unlock(v->loop);
    (void) video_format_fourcc;
    return v;
}

void pws_pw_video_stop(void *handle) {
    PwsPwVideo *v = handle;
    if (!v) return;
    if (v->loop) {
        g_pw.thread_loop_lock(v->loop);
        if (v->stream) g_pw.stream_destroy(v->stream);
        if (!v->uses_simple) {
            if (v->core) g_pw.core_disconnect(v->core);
            if (v->context) g_pw.context_destroy(v->context);
        }
        g_pw.thread_loop_unlock(v->loop);
        g_pw.thread_loop_stop(v->loop);
        g_pw.thread_loop_destroy(v->loop);
    }
    free(v);
}

uint32_t pws_pw_video_failed(const void *handle) {
    const PwsPwVideo *v = handle;
    return v ? (uint32_t) v->failed : 1u;
}

const char *pws_pw_video_error(const void *handle) {
    const PwsPwVideo *v = handle;
    return v ? v->error : "PipeWire video stopped";
}

/* ───────────────────────── Аудио-захват ───────────────────────── */

typedef struct PwsPwAudio {
    struct pw_thread_loop *loop;
    struct pw_stream *stream;
    struct spa_hook listener;
    int failed;
    char error[512];
    uint32_t requested_rate;
    uint32_t requested_channels;
    struct spa_audio_info_raw info;
    int have_info;
    void *user;
    pws_pw_audio_frame_cb callback;
} PwsPwAudio;

static void audio_state_changed(void *data, enum pw_stream_state old,
                                enum pw_stream_state state, const char *error) {
    (void) old;
    PwsPwAudio *a = data;
    if (state == PW_STREAM_STATE_ERROR) {
        a->failed = 1;
        copy_error(a->error, sizeof(a->error), error ? error : "PipeWire audio stream error");
    }
}

static void audio_param_changed(void *data, uint32_t id, const struct spa_pod *param) {
    PwsPwAudio *a = data;
    if (id != SPA_PARAM_Format || param == NULL) return;
    struct spa_audio_info_raw parsed;
    memset(&parsed, 0, sizeof(parsed));
    if (spa_format_audio_raw_parse(param, &parsed) == 0) {
        a->info = parsed;
        a->have_info = 1;
    }
}

static void audio_process(void *data) {
    PwsPwAudio *a = data;
    struct pw_buffer *buffer = g_pw.stream_dequeue_buffer(a->stream);
    if (!buffer) return;
    struct spa_buffer *buf = buffer->buffer;
    if (buf && buf->n_datas > 0) {
        struct spa_data *d = &buf->datas[0];
        struct spa_chunk *chunk = d->chunk;
        uint32_t channels = a->have_info ? a->info.channels : a->requested_channels;
        uint32_t rate = a->have_info ? a->info.rate : a->requested_rate;
        enum spa_audio_format fmt = a->have_info ? a->info.format : SPA_AUDIO_FORMAT_F32;
        if (fmt != SPA_AUDIO_FORMAT_F32) {
            a->failed = 1;
            copy_error(a->error, sizeof(a->error), "PipeWire audio: non-F32 format received");
            g_pw.stream_queue_buffer(a->stream, buffer);
            return;
        }
        if (d->data != NULL && chunk && channels > 0 && chunk->size > chunk->offset) {
            uint32_t bytes = chunk->size - chunk->offset;
            uint32_t frames = bytes / (channels * sizeof(float));
            if (frames > 0 && a->callback) {
                const float *samples = (const float *) ((const uint8_t *) d->data + chunk->offset);
                a->callback(a->user, samples, frames, channels, rate);
            }
        }
    }
    g_pw.stream_queue_buffer(a->stream, buffer);
}

static const struct pw_stream_events audio_events = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = audio_state_changed,
    .param_changed = audio_param_changed,
    .process = audio_process,
};

void *pws_pw_audio_start(uint32_t rate, uint32_t channels, pws_pw_audio_frame_cb callback,
                         void *user, char *error, size_t error_len) {
    if (pw_api_ensure() != 0) {
        copy_error(error, error_len, "libpipewire-0.3.so.0 unavailable");
        return NULL;
    }
    PwsPwAudio *a = calloc(1, sizeof(PwsPwAudio));
    if (!a) {
        copy_error(error, error_len, "out of memory for PipeWire audio");
        return NULL;
    }
    a->requested_rate = rate;
    a->requested_channels = channels;
    a->user = user;
    a->callback = callback;
    a->loop = g_pw.thread_loop_new("pw-stream-audio", NULL);
    if (!a->loop) {
        copy_error(error, error_len, "pw_thread_loop_new failed");
        free(a);
        return NULL;
    }
    g_pw.thread_loop_lock(a->loop);
    g_pw.thread_loop_start(a->loop);

    struct pw_properties *props = g_pw.properties_new_string(
        "media.type=Audio media.category=Capture media.role=Music "
        "stream.capture.sink=true node.name=ProteWine-Stream-Audio "
        "node.dont-reconnect=true application.name=ProteWine");
    if (!props) {
        copy_error(error, error_len, "pw_properties_new_string failed");
        g_pw.thread_loop_unlock(a->loop);
        g_pw.thread_loop_stop(a->loop);
        g_pw.thread_loop_destroy(a->loop);
        free(a);
        return NULL;
    }
    a->stream = g_pw.stream_new_simple(g_pw.thread_loop_get_loop(a->loop),
        "ProteWine Stream Audio", props, &audio_events, a);
    if (!a->stream) {
        copy_error(error, error_len, "pw_stream_new_simple failed");
        g_pw.thread_loop_unlock(a->loop);
        g_pw.thread_loop_stop(a->loop);
        g_pw.thread_loop_destroy(a->loop);
        free(a);
        return NULL;
    }

    uint8_t params_buffer[512];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(params_buffer, sizeof(params_buffer));
    const struct spa_pod *params[2];
    uint32_t n_params = 0;
    struct spa_audio_info_raw ai;
    memset(&ai, 0, sizeof(ai));
    ai.format = SPA_AUDIO_FORMAT_F32;
    ai.rate = rate ? rate : 48000;
    ai.channels = channels ? channels : 2;
    ai.position[0] = SPA_AUDIO_CHANNEL_FL;
    ai.position[1] = SPA_AUDIO_CHANNEL_FR;
    params[n_params++] = spa_format_audio_raw_build(&b, SPA_PARAM_EnumFormat, &ai);
    params[n_params++] = spa_pod_builder_add_object(&b,
        SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_buffers, SPA_POD_CHOICE_RANGE_Int(8, 2, 16),
        SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_CHOICE_FLAGS_Int((1u << SPA_DATA_MemFd) | (1u << SPA_DATA_MemPtr)));

    enum pw_stream_flags flags = PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS;
    int res = g_pw.stream_connect(a->stream, PW_DIRECTION_INPUT, PW_ID_ANY, flags, params, n_params);
    if (res < 0) {
        snprintf(a->error, sizeof(a->error), "pw_stream_connect: %s", strerror(-res));
        copy_error(error, error_len, a->error);
        g_pw.stream_destroy(a->stream);
        g_pw.thread_loop_unlock(a->loop);
        g_pw.thread_loop_stop(a->loop);
        g_pw.thread_loop_destroy(a->loop);
        free(a);
        return NULL;
    }
    g_pw.thread_loop_unlock(a->loop);
    return a;
}

void pws_pw_audio_stop(void *handle) {
    PwsPwAudio *a = handle;
    if (!a) return;
    if (a->loop) {
        g_pw.thread_loop_lock(a->loop);
        if (a->stream) g_pw.stream_destroy(a->stream);
        g_pw.thread_loop_unlock(a->loop);
        g_pw.thread_loop_stop(a->loop);
        g_pw.thread_loop_destroy(a->loop);
    }
    free(a);
}

uint32_t pws_pw_audio_failed(const void *handle) {
    const PwsPwAudio *a = handle;
    return a ? (uint32_t) a->failed : 1u;
}

const char *pws_pw_audio_error(const void *handle) {
    const PwsPwAudio *a = handle;
    return a ? a->error : "PipeWire audio stopped";
}
