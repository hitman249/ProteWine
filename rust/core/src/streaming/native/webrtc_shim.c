/*
 * Динамический C-мост к GStreamer webrtcbin.
 *
 * GStreamer используется исключительно как транспорт WebRTC (ICE/DTLS-SRTP/
 * SCTP DataChannel): собственный нативный код ProteWine готовит RTP-пакеты
 * (rtp.rs) и отдаёт/забирает их через appsrc/appsink. В дистрибутив
 * GStreamer не входит; библиотеки ищем через dlopen, заголовки не нужны.
 * Все сигналы GStreamer обрабатываются через обычные C-callback'и и
 * складываются в очередь событий, которую забирает Rust-сессия.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>

/* GstBuffer: публичные поля (GstBuffer/GstMiniObject стабильны с 1.0).
 * Нужны только PTS/DTS, чтобы appsrc в GST_FORMAT_TIME отдавал RTP-пакеты
 * без предупреждений rtpbin о несовпадении формата сегмента. */
typedef struct {
    unsigned long type;
    int refcount;
    int lockstate;
    unsigned int flags;
    void *copy;
    void *dispose;
    void *free;
    unsigned int priv_uint;
    void *priv_pointer;
} PwsGstMiniObject;
typedef struct {
    PwsGstMiniObject mini;
    void *pool;
    uint64_t pts;
    uint64_t dts;
    uint64_t duration;
    uint64_t offset;
    uint64_t offset_end;
} PwsGstBuffer;
_Static_assert(sizeof(PwsGstBuffer) == 112, "GstBuffer layout mismatch");
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define PWS_EVENT_SDP_OFFER 1
#define PWS_EVENT_SDP_ANSWER 2
#define PWS_EVENT_ICE 3
#define PWS_EVENT_STATE 4
#define PWS_EVENT_CHANNEL_OPEN 5
#define PWS_EVENT_CHANNEL_MSG 6
#define PWS_EVENT_MEDIA_RTP 7
#define PWS_EVENT_ERROR 8
#define PWS_EVENT_CHANNEL_CLOSE 9

typedef struct PwsWebrtcEvent {
    int kind;
    int media;
    int payload_type;
    int mline;
    int state;
    int channel;
    uint32_t ssrc;
    uint8_t *data;
    size_t size;
    char *text;
} PwsWebrtcEvent;

typedef struct PwsWebrtcMetrics {
    double rtt_ms;
    double jitter_ms;
    double loss_percent;
    double fraction_lost;
    uint64_t packets_received;
    uint64_t bytes_received;
    uint64_t bytes_sent;
    uint64_t packets_lost;
    int have_remote_inbound;
    int have_inbound;
    int have_outbound;
    int connection_state;
    int ice_state;
    int ice_gathering;
} PwsWebrtcMetrics;

typedef struct PwsWebrtcSession PwsWebrtcSession;

typedef struct EventNode {
    PwsWebrtcEvent event;
    struct EventNode *next;
} EventNode;

struct PwsWebrtcSession {
    int host;
    /* Расширенные RTP-метки времени для PTS буферов appsrc (TIME-формат):
     * rtp_ext_ts накапливается по 32-битным RTP timestamp с учётом wrap. */
    uint32_t rtp_last_ts[2];
    uint64_t rtp_ext_ts[2];
    int rtp_ts_init[2];
    void *pipeline;
    void *webrtc;
    void *video_src;
    void *audio_src;
    void *control_channel;
    void *input_channel;
    int channel_control_owned;
    int channel_input_owned;
    pthread_mutex_t lock;
    pthread_cond_t cond;
    EventNode *head;
    EventNode *tail;
    int closing;
    char error[256];
    PwsWebrtcMetrics metrics;
};

/* ─────────────── таблица динамически загружаемых функций ─────────────── */

typedef void (*GstInitFn)(int *, char ***);
typedef void *(*GstElementFactoryMakeFn)(const char *, const char *);
typedef void *(*GstElementFactoryFindFn)(const char *);
typedef void *(*GstPipelineNewFn)(const char *);
typedef int (*GstBinAddFn)(void *, void *);
typedef int (*GstElementSetStateFn)(void *, int);
typedef int (*GstElementSyncStateFn)(void *);
typedef void *(*GstElementGetStaticPadFn)(void *, const char *);
typedef void *(*GstElementRequestPadFn)(void *, const char *);
typedef int (*GstPadLinkFn)(void *, void *);
typedef int (*GstPadGetDirectionFn)(void *);
typedef void (*GstObjectUnrefFn)(void *);
typedef void *(*GstObjectRefSinkFn)(void *);
typedef void *(*GstBufferNewMemdupFn)(const void *, size_t);
typedef size_t (*GstBufferGetSizeFn)(void *);
typedef int (*GstBufferExtractDupFn)(void *, size_t, size_t, void **, size_t *);
typedef void *(*GstCapsFromStringFn)(const char *);
typedef void (*GstCapsUnrefFn)(void *);
typedef void *(*GstSampleGetCapsFn)(void *);
typedef void *(*GstSampleGetBufferFn)(void *);
typedef void (*GstSampleUnrefFn)(void *);
typedef void *(*GstCapsGetStructureFn)(void *, unsigned int);
typedef void *(*GstStructureNewFromStringFn)(const char *);
typedef void *(*GstStructureNewEmptyFn)(const char *);
typedef void (*GstStructureFreeFn)(void *);
typedef const char *(*GstStructureGetNameFn)(const void *);
typedef const char *(*GstStructureGetStringFn)(const void *, const char *);
typedef int (*GstStructureGetUintFn)(const void *, const char *, unsigned int *);
typedef int (*GstStructureGetIntFn)(const void *, const char *, int *);
typedef int (*GstStructureGetInt64Fn)(const void *, const char *, int64_t *);
typedef int (*GstStructureGetUint64Fn)(const void *, const char *, uint64_t *);
typedef int (*GstStructureGetDoubleFn)(const void *, const char *, double *);
typedef int (*GstStructureGetBooleanFn)(const void *, const char *, int *);
typedef int (*GstStructureGetFn)(const void *, const char *, ...);
typedef void (*GstStructureSetFn)(void *, const char *, ...);
typedef int (*GstStructureForeachFn)(const void *, int (*)(unsigned int, const void *, void *), void *);
typedef void *(*GstValueGetStructureFn)(const void *);
 typedef void *(*GBytesGetDataFn)(const void *, size_t *);
typedef void *(*GstPromiseNewFn)(void);
typedef void *(*GstPromiseNewChangeFn)(void (*)(void *, void *), void *, void *);
typedef int (*GstPromiseWaitFn)(void *);
typedef void *(*GstPromiseGetReplyFn)(void *);
typedef void (*GstPromiseUnrefFn)(void *);
typedef void (*GstPromiseInterruptFn)(void *);
typedef void *(*GstAppSinkPullSampleFn)(void *);
typedef void (*GstAppSrcSetCapsFn)(void *, void *);
typedef int (*GstAppSrcPushBufferFn)(void *, void *);
typedef void (*GstAppSrcSetMaxBytesFn)(void *, uint64_t);
typedef void (*GstAppSrcSetLeakyFn)(void *, int);
typedef uint64_t (*GstAppSrcGetLevelFn)(void *);
typedef void (*GstSdpNewFn)(void **);
typedef int (*GstSdpParseBufferFn)(const uint8_t *, uint32_t, void *);
typedef char *(*GstSdpAsTextFn)(const void *);
typedef void (*GstSdpFreeFn)(void *);
typedef unsigned long (*GstSdpTypeFn)(void);
typedef void *(*GstSdpDescNewFn)(int, void *);
typedef void (*GstSdpDescFreeFn)(void *);
typedef void (*GstUtilSetObjectArgFn)(void *, const char *, const char *);

typedef void (*GObjectSetFn)(void *, const char *, ...);
typedef void (*GObjectGetFn)(void *, const char *, ...);
typedef void *(*GObjectRefFn)(void *);
typedef void (*GObjectUnrefFn)(void *);
typedef unsigned long (*GSignalConnectDataFn)(void *, const char *, void *, void *, void *, int);
typedef void (*GSignalEmitByNameFn)(void *, const char *, ...);
typedef void *(*GBytesNewFn)(const void *, size_t);
typedef void (*GBytesUnrefFn)(void *);
typedef void (*GFreeFn)(void *);
typedef void (*GErrorFreeFn)(void *);
typedef const char *(*GQuarkToStringFn)(unsigned int);

typedef int (*GstWebrtcSendDataFn)(void *, void *, void **);
typedef void *(*GstWebrtcDataChannelGetTypeFn)(void);
typedef unsigned long (*GstPriorityGetTypeFn)(void);

typedef struct WebRtcApi {
    void *lib_gst;
    void *lib_gstapp;
    void *lib_gstsdp;
    void *lib_gstwebrtc;
    void *lib_gobject;
    void *lib_glib;
    int loaded;
    char error[256];

    GstInitFn gst_init;
    GstElementFactoryMakeFn gst_element_factory_make;
    GstElementFactoryFindFn gst_element_factory_find;
    GstPipelineNewFn gst_pipeline_new;
    GstBinAddFn gst_bin_add;
    GstElementSetStateFn gst_element_set_state;
    GstElementSyncStateFn gst_element_sync_state_with_parent;
    GstElementGetStaticPadFn gst_element_get_static_pad;
    GstElementRequestPadFn gst_element_request_pad_simple;
    GstPadLinkFn gst_pad_link;
    GstPadGetDirectionFn gst_pad_get_direction;
    GstObjectUnrefFn gst_object_unref;
    GstObjectRefSinkFn gst_object_ref_sink;
    GstBufferNewMemdupFn gst_buffer_new_memdup;
    GstBufferGetSizeFn gst_buffer_get_size;
    GstBufferExtractDupFn gst_buffer_extract_dup;
    GstCapsFromStringFn gst_caps_from_string;
    GstCapsUnrefFn gst_caps_unref;
    GstSampleGetCapsFn gst_sample_get_caps;
    GstSampleGetBufferFn gst_sample_get_buffer;
    GstSampleUnrefFn gst_sample_unref;
    GstCapsGetStructureFn gst_caps_get_structure;
    GstStructureNewFromStringFn gst_structure_new_from_string;
    GstStructureFreeFn gst_structure_free;
    GstStructureGetNameFn gst_structure_get_name;
    GstStructureGetStringFn gst_structure_get_string;
    GstStructureGetUintFn gst_structure_get_uint;
    GstStructureGetIntFn gst_structure_get_int;
    GstStructureGetInt64Fn gst_structure_get_int64;
    GstStructureGetUint64Fn gst_structure_get_uint64;
    GstStructureGetDoubleFn gst_structure_get_double;
    GstStructureGetBooleanFn gst_structure_get_boolean;
    GstStructureGetFn gst_structure_get;
    GstStructureSetFn gst_structure_set;
    GstStructureForeachFn gst_structure_foreach;
    GstPromiseNewFn gst_promise_new;
    GstPromiseNewChangeFn gst_promise_new_with_change_func;
    GstPromiseWaitFn gst_promise_wait;
    GstPromiseGetReplyFn gst_promise_get_reply;
    GstPromiseUnrefFn gst_promise_unref;
    GstPromiseInterruptFn gst_promise_interrupt;
    GstAppSinkPullSampleFn gst_app_sink_pull_sample;
    GstAppSrcSetCapsFn gst_app_src_set_caps;
    GstAppSrcPushBufferFn gst_app_src_push_buffer;
    GstAppSrcSetMaxBytesFn gst_app_src_set_max_bytes;
    GstAppSrcSetLeakyFn gst_app_src_set_leaky_type;
    GstAppSrcGetLevelFn gst_app_src_get_level;
    GstSdpNewFn gst_sdp_message_new;
    GstSdpParseBufferFn gst_sdp_message_parse_buffer;
    GstSdpAsTextFn gst_sdp_message_as_text;
    GstSdpFreeFn gst_sdp_message_free;
    GstSdpTypeFn gst_webrtc_session_description_get_type;
    GstSdpDescNewFn gst_webrtc_session_description_new;
    GstSdpDescFreeFn gst_webrtc_session_description_free;
    GstWebrtcSendDataFn gst_webrtc_data_channel_send_data_full;
    GstWebrtcDataChannelGetTypeFn gst_webrtc_data_channel_get_type;
    GstPriorityGetTypeFn gst_webrtc_priority_type_get_type;
    GBytesGetDataFn g_bytes_get_data;
    GstUtilSetObjectArgFn gst_util_set_object_arg;
    GstValueGetStructureFn gst_value_get_structure;

    GObjectSetFn g_object_set;
    GObjectGetFn g_object_get;
    GObjectRefFn g_object_ref;
    GObjectUnrefFn g_object_unref;
    GSignalConnectDataFn g_signal_connect_data;
    GSignalEmitByNameFn g_signal_emit_by_name;
    GBytesNewFn g_bytes_new;
    GBytesUnrefFn g_bytes_unref;
    GFreeFn g_free;
    GErrorFreeFn g_error_free;
    GQuarkToStringFn g_quark_to_string;
} WebRtcApi;

static WebRtcApi g_api;
static pthread_mutex_t g_api_lock = PTHREAD_MUTEX_INITIALIZER;

static void set_error_text(char *err, size_t len, const char *text) {
    if (err && len) snprintf(err, len, "%s", text ? text : "");
}

static void *sym_req(void *lib, const char *name, char *err, size_t len) {
    void *p = dlsym(lib, name);
    if (!p) snprintf(err, len, "GStreamer: symbol %s not found", name);
    return p;
}

static void *open_lib(const char *a, const char *b, const char *c) {
    void *h = dlopen(a, RTLD_NOW | RTLD_GLOBAL);
    if (!h && b) h = dlopen(b, RTLD_NOW | RTLD_GLOBAL);
    if (!h && c) h = dlopen(c, RTLD_NOW | RTLD_GLOBAL);
    return h;
}

/* ─────────────── фиксированный диапазон локальных ICE-портов ─────────────── */
/*
 * webrtcbin (GstWebRTCNice) создаёт ICE-стрим через nice_agent_add_stream() и
 * сразу после этого запускает сбор кандидатов. Своего API для диапазона портов
 * у webrtcbin нет (GstWebRTCNice умеет только ice-tcp/ice-udp), а libnice
 * задаёт диапазон через nice_agent_set_port_range(agent, stream_id, ...), где
 * stream_id известен только после add_stream. Поэтому ProteWine экспортирует
 * символ nice_agent_add_stream в своей таблице динамических символов
 * (`--export-dynamic`, его понимают и GNU ld, и линкер zig), и динамический
 * линкер направляет вызовы libgstwebrtcnice в нашу обёртку: сразу после
 * создания стрима выставляем диапазон портов. Тогда локальные UDP/TCP-passive кандидаты, а значит и
 * рекламируемые host/srflx-порты, попадают в известный диапазон, который
 * можно пробросить на роутере.
 */
static pthread_mutex_t g_ice_lock = PTHREAD_MUTEX_INITIALIZER;
static unsigned int g_ice_port_min = 0;
static unsigned int g_ice_port_max = 0;
static void *g_libnice = NULL;
static unsigned int (*g_real_nice_agent_add_stream)(void *, unsigned int) = NULL;
static int (*g_real_nice_agent_set_port_range)(void *, unsigned int, unsigned int,
                                               unsigned int, unsigned int) = NULL;
static int g_ice_port_range_applied = 0;

/* Загрузить libnice (тем же soname, что использует gstwebrtcnice) и разрешить
 * настоящие функции. Вызывается до создания webrtcbin, чтобы плагин GStreamer
 * получил уже загруженную библиотеку. */
static void ice_port_range_init(void) {
    pthread_mutex_lock(&g_ice_lock);
    if (!g_libnice) {
        g_libnice = dlopen("libnice.so.10", RTLD_NOW | RTLD_GLOBAL);
        if (!g_libnice) g_libnice = dlopen("libnice.so", RTLD_NOW | RTLD_GLOBAL);
    }
    if (g_libnice) {
        if (!g_real_nice_agent_add_stream) {
            g_real_nice_agent_add_stream = (unsigned int (*)(void *, unsigned int))
                dlsym(g_libnice, "nice_agent_add_stream");
        }
        if (!g_real_nice_agent_set_port_range) {
            g_real_nice_agent_set_port_range =
                (int (*)(void *, unsigned int, unsigned int, unsigned int, unsigned int))
                dlsym(g_libnice, "nice_agent_set_port_range");
        }
    }
    pthread_mutex_unlock(&g_ice_lock);
}

/* Диапазон локальных ICE-портов: min=0 или min>max выключает фиксацию (ОС
 * выбирает эфемерные порты сама). */
void pws_webrtc_set_ice_port_range(unsigned int min_port, unsigned int max_port) {
    pthread_mutex_lock(&g_ice_lock);
    if (min_port == 0 || max_port < min_port || max_port > 65535) {
        g_ice_port_min = 0;
        g_ice_port_max = 0;
    } else {
        g_ice_port_min = min_port;
        g_ice_port_max = max_port;
    }
    /* Флаг относится к последней применённой настройке: после смены диапазона
     * его нельзя считать подтверждённым старым стримом. */
    g_ice_port_range_applied = 0;
    pthread_mutex_unlock(&g_ice_lock);
}

/* Есть ли в системе libnice с нужным API (используется для диагностики). */
int pws_webrtc_ice_port_range_supported(void) {
    ice_port_range_init();
    return (g_real_nice_agent_add_stream && g_real_nice_agent_set_port_range) ? 1 : 0;
}

/* Перехватчик libnice: символ экспортируется бинарём ProteWine и перекрывает
 * одноимённый символ libnice для всех, кто грузит libnice позже. Реализация
 * достаётся через dlsym по хендлу libnice (минуя перехват). */
__attribute__((visibility("default"), used))
unsigned int nice_agent_add_stream(void *agent, unsigned int n_components) {
    unsigned int (*real_add_stream)(void *, unsigned int);
    int (*real_set_port_range)(void *, unsigned int, unsigned int,
                               unsigned int, unsigned int);
    unsigned int min_port;
    unsigned int max_port;

    pthread_mutex_lock(&g_ice_lock);
    real_add_stream = g_real_nice_agent_add_stream;
    real_set_port_range = g_real_nice_agent_set_port_range;
    min_port = g_ice_port_min;
    max_port = g_ice_port_max;
    pthread_mutex_unlock(&g_ice_lock);

    if (!real_add_stream) {
        ice_port_range_init();
        pthread_mutex_lock(&g_ice_lock);
        real_add_stream = g_real_nice_agent_add_stream;
        real_set_port_range = g_real_nice_agent_set_port_range;
        pthread_mutex_unlock(&g_ice_lock);
    }
    if (!real_add_stream) return 0;

    unsigned int stream_id = real_add_stream(agent, n_components);
    if (stream_id > 0 && real_set_port_range && min_port > 0 && max_port >= min_port) {
        for (unsigned int component = 1; component <= n_components; component++) {
            real_set_port_range(agent, stream_id, component, min_port, max_port);
        }
        pthread_mutex_lock(&g_ice_lock);
        g_ice_port_range_applied = 1;
        pthread_mutex_unlock(&g_ice_lock);
    }
    return stream_id;
}

/* Применился ли диапазон хотя бы к одному стриму (диагностика). */
int pws_webrtc_ice_port_range_applied(void) {
    pthread_mutex_lock(&g_ice_lock);
    int applied = g_ice_port_range_applied;
    pthread_mutex_unlock(&g_ice_lock);
    return applied;
}

/* Элементы, без которых webrtcbin неработоспособен: часть из них он создаёт
 * сам внутри себя (rtpbin в gst_webrtc_bin_init, rtpfunnel для max-bundle,
 * dtls/sctp/nice для транспорта) и при их отсутствии не проверяет NULL, а
 * падает с критическими ошибками GLib и segfault. Поэтому проверяем все
 * элементы заранее — и наличие фабрики, и реальное создание (фабрика может
 * остаться в реестре, а плагин не загрузиться из-за зависимостей). */
typedef struct {
    const char *element;
    const char *package;
} PwsRequiredElement;

static int check_required_elements(void) {
    static const PwsRequiredElement required[] = {
        /* rtpbin/rtpfunnel — gstreamer1.0-plugins-good (libgstrtpmanager) */
        {"rtpbin", "gstreamer1.0-plugins-good (Arch: gst-plugins-good)"},
        {"rtpfunnel", "gstreamer1.0-plugins-good (Arch: gst-plugins-good)"},
        {"nicesrc", "gstreamer1.0-nice / libnice"},
        {"nicesink", "gstreamer1.0-nice / libnice"},
        {"dtlsenc", "gstreamer1.0-plugins-bad (dtls)"},
        {"dtlsdec", "gstreamer1.0-plugins-bad (dtls)"},
        {"sctpenc", "gstreamer1.0-plugins-bad (sctp)"},
        {"sctpdec", "gstreamer1.0-plugins-bad (sctp)"},
        {"webrtcbin", "gstreamer1.0-plugins-bad (webrtcbin)"},
    };
    for (size_t i = 0; i < sizeof(required) / sizeof(required[0]); i++) {
        void *factory = g_api.gst_element_factory_find(required[i].element);
        if (!factory) {
            snprintf(g_api.error, sizeof(g_api.error),
                     "webrtcbin: GStreamer element %s not found (install %s)",
                     required[i].element, required[i].package);
            return -1;
        }
        g_api.gst_object_unref(factory);
        void *element = g_api.gst_element_factory_make(required[i].element, NULL);
        if (!element) {
            snprintf(g_api.error, sizeof(g_api.error),
                     "webrtcbin: GStreamer element %s could not be loaded (install %s)",
                     required[i].element, required[i].package);
            return -1;
        }
        g_api.gst_object_ref_sink(element);
        g_api.gst_object_unref(element);
    }
    return 0;
}

static int webrtc_api_load(char *err, size_t len) {
    pthread_mutex_lock(&g_api_lock);
    if (g_api.loaded == 2) {
        pthread_mutex_unlock(&g_api_lock);
        return 0;
    }
    if (g_api.loaded == 3) {
        set_error_text(err, len, g_api.error);
        pthread_mutex_unlock(&g_api_lock);
        return -1;
    }
    g_api.loaded = 1;
    g_api.lib_gobject = open_lib("libgobject-2.0.so.0", "libgobject-2.0.so", NULL);
    g_api.lib_glib = open_lib("libglib-2.0.so.0", "libglib-2.0.so", NULL);
    g_api.lib_gst = open_lib("libgstreamer-1.0.so.0", "libgstreamer-1.0.so", NULL);
    g_api.lib_gstapp = open_lib("libgstapp-1.0.so.0", "libgstapp-1.0.so", NULL);
    g_api.lib_gstsdp = open_lib("libgstsdp-1.0.so.0", "libgstsdp-1.0.so", NULL);
    g_api.lib_gstwebrtc = open_lib("libgstwebrtc-1.0.so.0", "libgstwebrtc-1.0.so", NULL);
    if (!g_api.lib_gst || !g_api.lib_gobject || !g_api.lib_glib) {
        snprintf(g_api.error, sizeof(g_api.error),
                 "GStreamer is not installed (gstreamer1.0, gstreamer1.0-plugins-base and glib2 are required)");
        goto fail;
    }
    if (!g_api.lib_gstapp || !g_api.lib_gstsdp || !g_api.lib_gstwebrtc) {
        snprintf(g_api.error, sizeof(g_api.error),
                 "minimal GStreamer WebRTC set is incomplete: install gstreamer1.0-plugins-bad (libgstwebrtc) and libgstapp/libsdp");
        goto fail;
    }
#define REQ(lib, field, name) \
    do { *(void **)(&g_api.field) = sym_req(lib, name, g_api.error, sizeof(g_api.error)); \
         if (!g_api.field) goto fail; } while (0)
    REQ(g_api.lib_gst, gst_init, "gst_init");
    REQ(g_api.lib_gst, gst_element_factory_make, "gst_element_factory_make");
    REQ(g_api.lib_gst, gst_element_factory_find, "gst_element_factory_find");
    REQ(g_api.lib_gst, gst_pipeline_new, "gst_pipeline_new");
    REQ(g_api.lib_gst, gst_bin_add, "gst_bin_add");
    REQ(g_api.lib_gst, gst_element_set_state, "gst_element_set_state");
    REQ(g_api.lib_gst, gst_element_sync_state_with_parent, "gst_element_sync_state_with_parent");
    REQ(g_api.lib_gst, gst_element_get_static_pad, "gst_element_get_static_pad");
    REQ(g_api.lib_gst, gst_element_request_pad_simple, "gst_element_request_pad_simple");
    REQ(g_api.lib_gst, gst_pad_link, "gst_pad_link");
    REQ(g_api.lib_gst, gst_pad_get_direction, "gst_pad_get_direction");
    REQ(g_api.lib_gst, gst_object_unref, "gst_object_unref");
    REQ(g_api.lib_gst, gst_object_ref_sink, "gst_object_ref_sink");
    REQ(g_api.lib_gst, gst_buffer_new_memdup, "gst_buffer_new_memdup");
    REQ(g_api.lib_gst, gst_buffer_get_size, "gst_buffer_get_size");
    REQ(g_api.lib_gst, gst_buffer_extract_dup, "gst_buffer_extract_dup");
    REQ(g_api.lib_gst, gst_caps_from_string, "gst_caps_from_string");
    REQ(g_api.lib_gst, gst_caps_unref, "gst_caps_unref");
    REQ(g_api.lib_gst, gst_sample_get_caps, "gst_sample_get_caps");
    REQ(g_api.lib_gst, gst_sample_get_buffer, "gst_sample_get_buffer");
    REQ(g_api.lib_gst, gst_sample_unref, "gst_sample_unref");
    REQ(g_api.lib_gst, gst_caps_get_structure, "gst_caps_get_structure");
    REQ(g_api.lib_gst, gst_structure_new_from_string, "gst_structure_new_from_string");
    REQ(g_api.lib_gst, gst_structure_free, "gst_structure_free");
    REQ(g_api.lib_gst, gst_structure_get_name, "gst_structure_get_name");
    REQ(g_api.lib_gst, gst_structure_get_string, "gst_structure_get_string");
    REQ(g_api.lib_gst, gst_structure_get_uint, "gst_structure_get_uint");
    REQ(g_api.lib_gst, gst_structure_get_int, "gst_structure_get_int");
    REQ(g_api.lib_gst, gst_structure_get_int64, "gst_structure_get_int64");
    REQ(g_api.lib_gst, gst_structure_get_uint64, "gst_structure_get_uint64");
    REQ(g_api.lib_gst, gst_structure_get_double, "gst_structure_get_double");
    REQ(g_api.lib_gst, gst_structure_get_boolean, "gst_structure_get_boolean");
    REQ(g_api.lib_gst, gst_structure_get, "gst_structure_get");
    REQ(g_api.lib_gst, gst_structure_set, "gst_structure_set");
    REQ(g_api.lib_gst, gst_structure_foreach, "gst_structure_foreach");
    REQ(g_api.lib_gst, gst_promise_new, "gst_promise_new");
    REQ(g_api.lib_gst, gst_promise_new_with_change_func, "gst_promise_new_with_change_func");
    REQ(g_api.lib_gst, gst_promise_wait, "gst_promise_wait");
    REQ(g_api.lib_gst, gst_promise_get_reply, "gst_promise_get_reply");
    REQ(g_api.lib_gst, gst_promise_unref, "gst_promise_unref");
    REQ(g_api.lib_gst, gst_promise_interrupt, "gst_promise_interrupt");
    REQ(g_api.lib_gst, gst_value_get_structure, "gst_value_get_structure");
    REQ(g_api.lib_gst, gst_util_set_object_arg, "gst_util_set_object_arg");
    REQ(g_api.lib_gstapp, gst_app_sink_pull_sample, "gst_app_sink_pull_sample");
    REQ(g_api.lib_gstapp, gst_app_src_set_caps, "gst_app_src_set_caps");
    REQ(g_api.lib_gstapp, gst_app_src_push_buffer, "gst_app_src_push_buffer");
    REQ(g_api.lib_gstapp, gst_app_src_set_max_bytes, "gst_app_src_set_max_bytes");
    *(void **)(&g_api.gst_app_src_set_leaky_type) = dlsym(g_api.lib_gstapp, "gst_app_src_set_leaky_type");
    *(void **)(&g_api.gst_app_src_get_level) = dlsym(g_api.lib_gstapp, "gst_app_src_get_current_level_bytes");
    REQ(g_api.lib_gstsdp, gst_sdp_message_new, "gst_sdp_message_new");
    REQ(g_api.lib_gstsdp, gst_sdp_message_parse_buffer, "gst_sdp_message_parse_buffer");
    REQ(g_api.lib_gstsdp, gst_sdp_message_as_text, "gst_sdp_message_as_text");
    REQ(g_api.lib_gstsdp, gst_sdp_message_free, "gst_sdp_message_free");
    REQ(g_api.lib_gstwebrtc, gst_webrtc_session_description_get_type, "gst_webrtc_session_description_get_type");
    REQ(g_api.lib_gstwebrtc, gst_webrtc_session_description_new, "gst_webrtc_session_description_new");
    REQ(g_api.lib_gstwebrtc, gst_webrtc_session_description_free, "gst_webrtc_session_description_free");
    REQ(g_api.lib_gstwebrtc, gst_webrtc_data_channel_send_data_full, "gst_webrtc_data_channel_send_data_full");
    REQ(g_api.lib_gstwebrtc, gst_webrtc_priority_type_get_type, "gst_webrtc_priority_type_get_type");
    REQ(g_api.lib_glib, g_bytes_get_data, "g_bytes_get_data");
    REQ(g_api.lib_gobject, g_object_set, "g_object_set");
    REQ(g_api.lib_gobject, g_object_get, "g_object_get");
    REQ(g_api.lib_gobject, g_object_ref, "g_object_ref");
    REQ(g_api.lib_gobject, g_object_unref, "g_object_unref");
    REQ(g_api.lib_gobject, g_signal_connect_data, "g_signal_connect_data");
    REQ(g_api.lib_gobject, g_signal_emit_by_name, "g_signal_emit_by_name");
    REQ(g_api.lib_glib, g_bytes_new, "g_bytes_new");
    REQ(g_api.lib_glib, g_bytes_unref, "g_bytes_unref");
    REQ(g_api.lib_glib, g_free, "g_free");
    REQ(g_api.lib_glib, g_error_free, "g_error_free");
    REQ(g_api.lib_glib, g_quark_to_string, "g_quark_to_string");
#undef REQ
    g_api.gst_init(NULL, NULL);
    ice_port_range_init();
    if (check_required_elements() != 0) goto fail;
    g_api.loaded = 2;
    pthread_mutex_unlock(&g_api_lock);
    return 0;
fail:
    g_api.loaded = 3;
    set_error_text(err, len, g_api.error);
    pthread_mutex_unlock(&g_api_lock);
    return -1;
}

int pws_webrtc_available(char *err, size_t err_len) {
    return webrtc_api_load(err, err_len);
}

void pws_webrtc_free(void *ptr) { free(ptr); }

/* ───────────────────────── очередь событий ───────────────────────── */

static void event_push(PwsWebrtcSession *s, int kind, int media, int payload_type,
                       int mline, int state, int channel, uint32_t ssrc,
                       const void *data, size_t size, const char *text) {
    if (!s) return;
    uint8_t *copy = NULL;
    if (data && size) {
        copy = malloc(size);
        if (!copy) return;
        memcpy(copy, data, size);
    }
    char *text_copy = text ? strdup(text) : NULL;
    EventNode *node = calloc(1, sizeof(*node));
    if (!node) {
        free(copy);
        free(text_copy);
        return;
    }
    node->event.kind = kind;
    node->event.media = media;
    node->event.payload_type = payload_type;
    node->event.mline = mline;
    node->event.state = state;
    node->event.channel = channel;
    node->event.ssrc = ssrc;
    node->event.data = copy;
    node->event.size = data && size ? size : 0;
    node->event.text = text_copy;
    pthread_mutex_lock(&s->lock);
    if (s->closing) {
        pthread_mutex_unlock(&s->lock);
        free(copy);
        free(text_copy);
        free(node);
        return;
    }
    if (s->tail) s->tail->next = node;
    else s->head = node;
    s->tail = node;
    pthread_cond_broadcast(&s->cond);
    pthread_mutex_unlock(&s->lock);
}

void pws_webrtc_event_free(PwsWebrtcEvent *event) {
    if (!event) return;
    free(event->data);
    free(event->text);
    event->data = NULL;
    event->text = NULL;
}

int pws_webrtc_poll_event(PwsWebrtcSession *s, PwsWebrtcEvent *out, int timeout_ms) {
    if (!s || !out) return -1;
    pthread_mutex_lock(&s->lock);
    while (!s->head && !s->closing) {
        if (timeout_ms <= 0) break;
        struct timespec ts;
        clock_gettime(CLOCK_REALTIME, &ts);
        ts.tv_sec += timeout_ms / 1000;
        ts.tv_nsec += (long)(timeout_ms % 1000) * 1000000L;
        if (ts.tv_nsec >= 1000000000L) {
            ts.tv_sec += 1;
            ts.tv_nsec -= 1000000000L;
        }
        pthread_cond_timedwait(&s->cond, &s->lock, &ts);
    }
    EventNode *node = s->head;
    if (!node) {
        pthread_mutex_unlock(&s->lock);
        return 0;
    }
    s->head = node->next;
    if (!s->head) s->tail = NULL;
    pthread_mutex_unlock(&s->lock);
    *out = node->event;
    free(node);
    return 1;
}

/* ───────────────────────── сигналы webrtcbin ───────────────────────── */

static void on_offer_created(void *promise, void *user);
static void on_answer_created(void *promise, void *user);
static void on_remote_desc_set(void *promise, void *user);

static void emit_local_description(void *webrtc, void *sd) {
    void *promise = g_api.gst_promise_new();
    g_api.g_signal_emit_by_name(webrtc, "set-local-description", sd, promise);
    g_api.gst_promise_interrupt(promise);
    g_api.gst_promise_unref(promise);
}

static void on_negotiation_needed(void *webrtc, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!s || !s->host || !webrtc) return;
    void *promise = g_api.gst_promise_new_with_change_func(on_offer_created, s, NULL);
    g_api.g_signal_emit_by_name(webrtc, "create-offer", NULL, promise);
}

static void on_offer_created(void *promise, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!s || !promise) return;
    /* GstPromiseResult: PENDING=0, INTERRUPTED=1, REPLIED=2, EXPIRED=3. */
    if (g_api.gst_promise_wait(promise) != 2) {
        g_api.gst_promise_unref(promise);
        event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0, "webrtcbin: create-offer failed");
        return;
    }
    const void *reply = g_api.gst_promise_get_reply(promise);
    void *offer = NULL;
    if (reply) {
        unsigned long sdp_type = g_api.gst_webrtc_session_description_get_type();
        g_api.gst_structure_get(reply, "offer", sdp_type, &offer, NULL);
    }
    g_api.gst_promise_unref(promise);
    if (!offer) {
        event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0, "webrtcbin: empty offer");
        return;
    }
    /* GstWebRTCSessionDescription: { GstWebRTCSDPType type; GstSDPMessage *sdp; } */
    struct DescLayout { int type; void *sdp; };
    struct DescLayout *layout = (struct DescLayout *)offer;
    void *sdp_msg = layout->sdp;
    if (sdp_msg) {
        char *text = g_api.gst_sdp_message_as_text(sdp_msg);
        emit_local_description(s->webrtc, offer);
        if (text) {
            event_push(s, PWS_EVENT_SDP_OFFER, 0, 0, 0, 0, -1, 0, NULL, 0, text);
            g_api.g_free(text);
        }
    } else {
        emit_local_description(s->webrtc, offer);
    }
    g_api.gst_webrtc_session_description_free(offer);
}

static void on_answer_created(void *promise, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!s || !promise) return;
    if (g_api.gst_promise_wait(promise) != 2) {
        g_api.gst_promise_unref(promise);
        event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0, "webrtcbin: create-answer failed");
        return;
    }
    const void *reply = g_api.gst_promise_get_reply(promise);
    void *answer = NULL;
    if (reply) {
        unsigned long sdp_type = g_api.gst_webrtc_session_description_get_type();
        g_api.gst_structure_get(reply, "answer", sdp_type, &answer, NULL);
    }
    g_api.gst_promise_unref(promise);
    if (!answer) {
        event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0, "webrtcbin: empty answer");
        return;
    }
    struct DescLayout { int type; void *sdp; };
    struct DescLayout *layout = (struct DescLayout *)answer;
    if (layout->sdp) {
        char *text = g_api.gst_sdp_message_as_text(layout->sdp);
        emit_local_description(s->webrtc, answer);
        if (text) {
            event_push(s, PWS_EVENT_SDP_ANSWER, 0, 0, 0, 0, -1, 0, NULL, 0, text);
            g_api.g_free(text);
        }
    } else {
        emit_local_description(s->webrtc, answer);
    }
    g_api.gst_webrtc_session_description_free(answer);
}

static void on_remote_desc_set(void *promise, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!promise) return;
    int result = g_api.gst_promise_wait(promise);
    const void *reply = result == 2 ? g_api.gst_promise_get_reply(promise) : NULL;
    g_api.gst_promise_unref(promise);
    /* При ошибке set-remote-description reply содержит структуру с полем
     * error; при успехе reply == NULL. */
    if (result != 2 || reply != NULL) {
        if (s) {
            event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0,
                       "webrtcbin: set-remote-description rejected (SDP/state error)");
        }
        return;
    }
    if (!s || s->host) return;
    void *next = g_api.gst_promise_new_with_change_func(on_answer_created, s, NULL);
    g_api.g_signal_emit_by_name(s->webrtc, "create-answer", NULL, next);
}

static void on_ice_candidate(void *webrtc, unsigned int mline, char *candidate, void *user) {
    (void)webrtc;
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    /* Пустая строка — маркер end-of-candidates (сбор завершён), а не кандидат:
     * не отдаём его наружу, чтобы он не попадал в счётчики и в лог. */
    if (!candidate || candidate[0] == '\0') return;
    event_push(s, PWS_EVENT_ICE, 0, 0, (int)mline, 0, -1, 0, NULL, 0, candidate);
}

static int channel_index(PwsWebrtcSession *s, void *channel, char *label_out, size_t label_cap) {
    if (label_out && label_cap) label_out[0] = '\0';
    if (!s || !channel) return -1;
    if (channel == s->control_channel) return 0;
    if (channel == s->input_channel) return 1;
    char *label = NULL;
    g_api.g_object_get(channel, "label", &label, NULL);
    int idx = -1;
    if (label) {
        if (strcmp(label, "control") == 0) idx = 0;
        else if (strcmp(label, "input") == 0) idx = 1;
        if (label_out && label_cap) snprintf(label_out, label_cap, "%s", label);
        g_api.g_free(label);
    }
    if (idx == 0 && !s->control_channel) {
        s->control_channel = channel;
        s->channel_control_owned = 1;
    } else if (idx == 1 && !s->input_channel) {
        s->input_channel = channel;
        s->channel_input_owned = 1;
    }
    return idx;
}

static void on_channel_open(void *channel, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    int idx = channel_index(s, channel, NULL, 0);
    event_push(s, PWS_EVENT_CHANNEL_OPEN, 0, 0, 0, 0, idx, 0, NULL, 0, NULL);
}

static void on_channel_close(void *channel, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    int idx = channel_index(s, channel, NULL, 0);
    event_push(s, PWS_EVENT_CHANNEL_CLOSE, 0, 0, 0, 0, idx, 0, NULL, 0, NULL);
}

static void on_channel_message_data(void *channel, void *bytes, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!bytes) return;
    int idx = channel_index(s, channel, NULL, 0);
    size_t size = 0;
    const void *data = NULL;
    /* g_bytes_get_data отсутствует в таблице: используем g_bytes_ref? Нужна
     * функция glib; вызовем через dlsym один раз. */
    data = g_api.g_bytes_get_data(bytes, &size);
    event_push(s, PWS_EVENT_CHANNEL_MSG, 0, 0, 0, 0, idx, 0, data, size, NULL);
}

static void on_channel_message_string(void *channel, const char *str, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!str) return;
    int idx = channel_index(s, channel, NULL, 0);
    event_push(s, PWS_EVENT_CHANNEL_MSG, 0, 0, 0, 0, idx, 0, str, strlen(str), NULL);
}

static void connect_channel(PwsWebrtcSession *s, void *channel) {
    if (!s || !channel) return;
    g_api.g_signal_connect_data(channel, "on-open", (void *)on_channel_open, s, NULL, 0);
    g_api.g_signal_connect_data(channel, "on-close", (void *)on_channel_close, s, NULL, 0);
    g_api.g_signal_connect_data(channel, "on-message-data", (void *)on_channel_message_data, s, NULL, 0);
    g_api.g_signal_connect_data(channel, "on-message-string", (void *)on_channel_message_string, s, NULL, 0);
}

static void on_data_channel(void *webrtc, void *channel, void *user) {
    (void)webrtc;
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!channel) return;
    /* Локально созданные каналы не приходят повторно через on-data-channel. */
    if (channel == s->control_channel || channel == s->input_channel) return;
    /* Удалённый канал приходит заимствованной ссылкой: держим свою. */
    g_api.g_object_ref(channel);
    int idx = channel_index(s, channel, NULL, 0);
    if (idx < 0) {
        g_api.g_object_unref(channel);
        return;
    }
    connect_channel(s, channel);
    /* on-data-channel у webrtcbin эмитится уже в состоянии OPEN; сигнал
     * on-open для удалённого канала задним числом не придёт. */
    event_push(s, PWS_EVENT_CHANNEL_OPEN, 0, 0, 0, 0, idx, 0, NULL, 0, NULL);
}

static int on_new_sample(void *sink, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!sink) return 0;
    void *sample = g_api.gst_app_sink_pull_sample(sink);
    if (!sample) return 0;
    void *caps = g_api.gst_sample_get_caps(sample);
    void *buffer = g_api.gst_sample_get_buffer(sample);
    int media = 0;
    int payload_type = 0;
    uint32_t ssrc = 0;
    if (caps) {
        void *st = g_api.gst_caps_get_structure(caps, 0);
        if (st) {
            const char *enc = g_api.gst_structure_get_string(st, "encoding-name");
            g_api.gst_structure_get_int(st, "payload", &payload_type);
            g_api.gst_structure_get_uint(st, "ssrc", &ssrc);
            if (enc && (strcmp(enc, "OPUS") == 0 || strcmp(enc, "opus") == 0)) media = 1;
            else media = 0;
        }
    }
    if (buffer) {
        size_t size = g_api.gst_buffer_get_size(buffer);
        void *data = NULL;
        size_t dup_size = 0;
        if (size > 0 && g_api.gst_buffer_extract_dup(buffer, 0, size, &data, &dup_size) && data) {
            event_push(s, PWS_EVENT_MEDIA_RTP, media, payload_type, 0, 0, -1, ssrc, data, dup_size, NULL);
            g_api.g_free(data);
        }
    }
    g_api.gst_sample_unref(sample);
    return 0;
}

static void on_pad_added(void *webrtc, void *pad, void *user) {
    (void)webrtc;
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!s || !pad || !s->pipeline) return;
    if (g_api.gst_pad_get_direction(pad) != 1) return; /* GST_PAD_SRC */
    void *sink = g_api.gst_element_factory_make("appsink", NULL);
    if (!sink) {
        event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0, "appsink unavailable: install gstreamer1.0-plugins-base");
        return;
    }
    g_api.g_object_set(sink, "emit-signals", 1, "sync", 0, "max-buffers", 1, "drop", 1, NULL);
    g_api.g_signal_connect_data(sink, "new-sample", (void *)on_new_sample, s, NULL, 0);
    g_api.gst_bin_add(s->pipeline, sink);
    void *sinkpad = g_api.gst_element_get_static_pad(sink, "sink");
    if (sinkpad) {
        if (g_api.gst_pad_link(pad, sinkpad) < 0) {
            event_push(s, PWS_EVENT_ERROR, 0, 0, 0, 0, -1, 0, NULL, 0, "failed to connect appsink to incoming RTP stream");
        }
        g_api.gst_object_unref(sinkpad);
    }
    g_api.gst_element_sync_state_with_parent(sink);
}

static void on_connection_state_notify(void *object, void *pspec, void *user) {
    (void)pspec;
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!s || !object) return;
    int cs = 0;
    int ice = 0;
    int gather = 0;
    g_api.g_object_get(object, "connection-state", &cs,
                       "ice-connection-state", &ice,
                       "ice-gathering-state", &gather, NULL);
    pthread_mutex_lock(&s->lock);
    s->metrics.connection_state = cs;
    s->metrics.ice_state = ice;
    s->metrics.ice_gathering = gather;
    pthread_mutex_unlock(&s->lock);
    event_push(s, PWS_EVENT_STATE, 0, 0, 0, cs, -1, 0, NULL, 0, NULL);
}

/* ───────────────────────── статистика webrtcbin ───────────────────────── */

typedef struct StatsAccum {
    PwsWebrtcMetrics m;
    int has_remote_video;
    int has_inbound_video;
} StatsAccum;

static int stats_field_cb(unsigned int field_id, const void *value, void *user) {
    StatsAccum *acc = (StatsAccum *)user;
    const char *name = g_api.g_quark_to_string(field_id);
    if (!name || !value) return 1;
    const void *st = g_api.gst_value_get_structure(value);
    if (!st) return 1;
    const char *kind = g_api.gst_structure_get_string(st, "kind");
    int is_video = kind && strcmp(kind, "video") == 0;
    if (strncmp(name, "rtp-remote-inbound-stream-stats_", 32) == 0) {
        if (!is_video && acc->has_remote_video) return 1;
        int64_t lost = 0;
        double frac = 0.0, jitter = 0.0, rtt = 0.0;
        g_api.gst_structure_get_int64(st, "packets-lost", &lost);
        g_api.gst_structure_get_double(st, "fraction-lost", &frac);
        g_api.gst_structure_get_double(st, "jitter", &jitter);
        int has_rtt = g_api.gst_structure_get_double(st, "round-trip-time", &rtt);
        acc->m.have_remote_inbound = 1;
        acc->m.packets_lost = lost > 0 ? (uint64_t)lost : 0;
        acc->m.fraction_lost = frac >= 0.0 ? frac : 0.0;
        if (jitter >= 0.0) acc->m.jitter_ms = jitter * 1000.0;
        if (has_rtt && rtt >= 0.0) acc->m.rtt_ms = rtt * 1000.0;
        if (is_video) acc->has_remote_video = 1;
    } else if (strncmp(name, "rtp-inbound-stream-stats_", 25) == 0) {
        if (!is_video && acc->has_inbound_video) return 1;
        int64_t lost = 0;
        double jitter = 0.0;
        uint64_t received = 0, bytes = 0;
        g_api.gst_structure_get_int64(st, "packets-lost", &lost);
        g_api.gst_structure_get_double(st, "jitter", &jitter);
        g_api.gst_structure_get_uint64(st, "packets-received", &received);
        g_api.gst_structure_get_uint64(st, "bytes-received", &bytes);
        acc->m.have_inbound = 1;
        if (acc->m.packets_lost == 0 && lost > 0) acc->m.packets_lost = (uint64_t)lost;
        if (jitter >= 0.0 && acc->m.jitter_ms == 0.0) acc->m.jitter_ms = jitter * 1000.0;
        acc->m.packets_received = received;
        acc->m.bytes_received = bytes;
        if (is_video) acc->has_inbound_video = 1;
    } else if (strncmp(name, "rtp-outbound-stream-stats_", 26) == 0) {
        if (!is_video) return 1;
        uint64_t bytes = 0;
        g_api.gst_structure_get_uint64(st, "bytes-sent", &bytes);
        acc->m.have_outbound = 1;
        acc->m.bytes_sent = bytes;
    }
    return 1;
}

static void on_stats_reply(void *promise, void *user) {
    PwsWebrtcSession *s = (PwsWebrtcSession *)user;
    if (!promise || !s) return;
    if (g_api.gst_promise_wait(promise) != 2) return;
    const void *reply = g_api.gst_promise_get_reply(promise);
    if (!reply) return;
    StatsAccum acc;
    memset(&acc, 0, sizeof(acc));
    pthread_mutex_lock(&s->lock);
    acc.m.rtt_ms = s->metrics.rtt_ms;
    acc.m.connection_state = s->metrics.connection_state;
    acc.m.ice_state = s->metrics.ice_state;
    acc.m.ice_gathering = s->metrics.ice_gathering;
    pthread_mutex_unlock(&s->lock);
    g_api.gst_structure_foreach(reply, stats_field_cb, &acc);
    if (acc.m.have_remote_inbound) {
        acc.m.loss_percent = acc.m.fraction_lost * 100.0;
    } else if (acc.m.have_inbound && acc.m.packets_received > 0) {
        double total = (double)acc.m.packets_received + (double)acc.m.packets_lost;
        acc.m.loss_percent = total > 0.0 ? (double)acc.m.packets_lost * 100.0 / total : 0.0;
        acc.m.fraction_lost = acc.m.loss_percent / 100.0;
    }
    pthread_mutex_lock(&s->lock);
    /* Сохраняем измеренные поля, не затирая состояния и RTT, если их нет. */
    if (acc.m.have_remote_inbound || acc.m.have_inbound) {
        s->metrics.rtt_ms = acc.m.rtt_ms;
        s->metrics.jitter_ms = acc.m.jitter_ms;
        s->metrics.loss_percent = acc.m.loss_percent;
        s->metrics.fraction_lost = acc.m.fraction_lost;
        s->metrics.packets_received = acc.m.packets_received;
        s->metrics.bytes_received = acc.m.bytes_received;
        s->metrics.packets_lost = acc.m.packets_lost;
        s->metrics.have_remote_inbound = acc.m.have_remote_inbound;
        s->metrics.have_inbound = acc.m.have_inbound;
    }
    if (acc.m.have_outbound) {
        s->metrics.bytes_sent = acc.m.bytes_sent;
        s->metrics.have_outbound = 1;
    }
    pthread_mutex_unlock(&s->lock);
}

void pws_webrtc_request_stats(PwsWebrtcSession *s) {
    if (!s || !s->webrtc) return;
    void *promise = g_api.gst_promise_new_with_change_func(on_stats_reply, s, NULL);
    g_api.g_signal_emit_by_name(s->webrtc, "get-stats", NULL, promise);
    g_api.gst_promise_unref(promise);
}

/* ───────────────────────── создание/управление ───────────────────────── */

static void *make_appsrc(PwsWebrtcSession *s, const char *caps_text, const char *name) {
    void *elem = g_api.gst_element_factory_make("appsrc", NULL);
    if (!elem) return NULL;
    /* GstFormat: UNDEFINED=0, DEFAULT=1, BYTES=2, TIME=3; appsrc в BYTES
     * ломает gst_segment_to_running_time в rtpbin (ожидает TIME). */
    g_api.g_object_set(elem, "is-live", 1, "stream-type", 0, "format", 3, NULL);
    /* UPSTREAM leaky (1): при переполнении отбрасываются новые буферы, а не
     * старые; Rust-сторона заранее проверяет уровень очереди целым кадром,
     * поэтому середина кадра не теряется. Лимит с запасом на 4K IDR. */
    if (g_api.gst_app_src_set_leaky_type) g_api.gst_app_src_set_leaky_type(elem, 1);
    g_api.gst_app_src_set_max_bytes(elem, 16u * 1024u * 1024u);
    void *caps = g_api.gst_caps_from_string(caps_text);
    if (caps) {
        g_api.gst_app_src_set_caps(elem, caps);
        g_api.gst_caps_unref(caps);
    }
    g_api.gst_bin_add(s->pipeline, elem);
    void *sinkpad = g_api.gst_element_request_pad_simple(s->webrtc, "sink_%u");
    void *srcpad = g_api.gst_element_get_static_pad(elem, "src");
    int linked = 0;
    if (sinkpad && srcpad) linked = g_api.gst_pad_link(srcpad, sinkpad) >= 0;
    if (srcpad) g_api.gst_object_unref(srcpad);
    if (sinkpad) g_api.gst_object_unref(sinkpad);
    if (!linked) {
        snprintf(s->error, sizeof(s->error), "failed to link %s with webrtcbin", name);
        return NULL;
    }
    g_api.gst_element_sync_state_with_parent(elem);
    return elem;
}

static void *create_data_channel(PwsWebrtcSession *s, const char *label, const char *options_text) {
    void *options = g_api.gst_structure_new_from_string(options_text);
    if (options) {
        /* Приоритет SCTP/DSCP задаётся только при конструировании канала:
         * ввод геймпада — high (4), надёжный контроль — medium (3). */
        int priority = 0;
        if (label && strcmp(label, "input") == 0) {
            priority = 4;
        } else if (label && strcmp(label, "control") == 0) {
            priority = 3;
        }
        if (priority > 0) {
            unsigned long priority_type = g_api.gst_webrtc_priority_type_get_type();
            g_api.gst_structure_set(options, "priority", priority_type, priority, NULL);
        }
    }
    void *channel = NULL;
    g_api.g_signal_emit_by_name(s->webrtc, "create-data-channel", label, options, &channel);
    if (options) g_api.gst_structure_free(options);
    if (channel) {
        connect_channel(s, channel);
    }
    return channel;
}

PwsWebrtcSession *pws_webrtc_create(int host, uint32_t video_pt, uint32_t audio_pt,
                                     uint32_t video_ssrc, uint32_t audio_ssrc,
                                     uint32_t latency_ms, const char *stun,
                                     const char *turn, const char *profile_level_id,
                                     char *err, size_t err_len) {
    if (err && err_len) err[0] = '\0';
    if (webrtc_api_load(err, err_len) != 0) return NULL;
    PwsWebrtcSession *s = calloc(1, sizeof(*s));
    if (!s) {
        set_error_text(err, err_len, "out of memory");
        return NULL;
    }
    s->host = host;
    pthread_mutex_init(&s->lock, NULL);
    pthread_cond_init(&s->cond, NULL);
    s->pipeline = g_api.gst_pipeline_new("protewine-stream");
    s->webrtc = g_api.gst_element_factory_make("webrtcbin", NULL);
    if (!s->pipeline || !s->webrtc) {
        set_error_text(err, err_len, "GStreamer: failed to create webrtcbin (install gstreamer1.0-plugins-bad)");
        goto fail;
    }
    g_api.gst_bin_add(s->pipeline, s->webrtc);
    g_api.gst_util_set_object_arg(s->webrtc, "bundle-policy", "max-bundle");
    g_api.g_object_set(s->webrtc, "latency", (unsigned int)latency_ms, NULL);
    if (stun && stun[0]) g_api.g_object_set(s->webrtc, "stun-server", stun, NULL);
    if (turn && turn[0]) g_api.g_object_set(s->webrtc, "turn-server", turn, NULL);
    g_api.g_signal_connect_data(s->webrtc, "on-negotiation-needed", (void *)on_negotiation_needed, s, NULL, 0);
    g_api.g_signal_connect_data(s->webrtc, "on-ice-candidate", (void *)on_ice_candidate, s, NULL, 0);
    g_api.g_signal_connect_data(s->webrtc, "on-data-channel", (void *)on_data_channel, s, NULL, 0);
    g_api.g_signal_connect_data(s->webrtc, "pad-added", (void *)on_pad_added, s, NULL, 0);
    g_api.g_signal_connect_data(s->webrtc, "notify::connection-state", (void *)on_connection_state_notify, s, NULL, 0);
    g_api.g_signal_connect_data(s->webrtc, "notify::ice-connection-state", (void *)on_connection_state_notify, s, NULL, 0);
    g_api.g_signal_connect_data(s->webrtc, "notify::ice-gathering-state", (void *)on_connection_state_notify, s, NULL, 0);

    /* Медиа-ветки создаём до перехода pipeline в READY: webrtcbin при
     * NULL->READY сам вызывает _update_need_negotiation(), и без sink-падов
     * это порождает лишний offer без медиа-линий. DataChannel, наоборот,
     * требуют уже READY-состояния webrtcbin. */
    if (host) {
        char video_caps[512];
        const char *plid = (profile_level_id && profile_level_id[0]) ? profile_level_id : "640028";
        snprintf(video_caps, sizeof(video_caps),
                 "application/x-rtp, media=(string)video, clock-rate=(int)90000, "
                 "encoding-name=(string)H264, payload=(int)%u, ssrc=(uint)%u, "
                 "packetization-mode=(string)1, profile-level-id=(string)%s",
                 video_pt, video_ssrc, plid);
        char audio_caps[512];
        snprintf(audio_caps, sizeof(audio_caps),
                 "application/x-rtp, media=(string)audio, clock-rate=(int)48000, "
                 "encoding-name=(string)OPUS, payload=(int)%u, ssrc=(uint)%u",
                 audio_pt, audio_ssrc);
        s->video_src = make_appsrc(s, video_caps, "video");
        s->audio_src = make_appsrc(s, audio_caps, "audio");
        if (!s->video_src || !s->audio_src) {
            set_error_text(err, err_len, s->error[0] ? s->error : "webrtcbin: appsrc not created");
            goto fail;
        }
    }
    if (g_api.gst_element_set_state(s->pipeline, 2) == 0) { /* GST_STATE_CHANGE_FAILURE=0 */
        set_error_text(err, err_len, "GStreamer: pipeline did not reach READY");
        goto fail;
    }
    if (host) {
        /* DataChannel создаём после READY: webrtcbin добавляет sctpenc/sctpdec
         * и синхронизирует их состояние с родителем. */
        s->control_channel = create_data_channel(
            s, "control",
            "application/x-webrtc-datachannel, ordered=(boolean)true, max-retransmits=(int)-1");
        if (!s->control_channel) {
            set_error_text(err, err_len, "webrtcbin: failed to create reliable DataChannel (usrsctp/libsctp unavailable)");
            goto fail;
        }
        s->channel_control_owned = 1;
        s->input_channel = create_data_channel(
            s, "input",
            "application/x-webrtc-datachannel, ordered=(boolean)false, max-retransmits=(int)0, max-packet-lifetime=(int)-1");
        if (!s->input_channel) {
            set_error_text(err, err_len, "webrtcbin: failed to create input DataChannel");
            goto fail;
        }
        s->channel_input_owned = 1;
    }
    if (g_api.gst_element_set_state(s->pipeline, 4) == 0) { /* GST_STATE_CHANGE_FAILURE */
        set_error_text(err, err_len, "GStreamer: pipeline did not reach PLAYING");
        goto fail;
    }
    return s;
fail:
    if (s->control_channel && s->channel_control_owned) g_api.g_object_unref(s->control_channel);
    if (s->input_channel && s->channel_input_owned) g_api.g_object_unref(s->input_channel);
    if (s->pipeline) {
        g_api.gst_element_set_state(s->pipeline, 1);
        g_api.gst_object_unref(s->pipeline);
    }
    pthread_mutex_destroy(&s->lock);
    pthread_cond_destroy(&s->cond);
    free(s);
    return NULL;
}

void pws_webrtc_destroy(PwsWebrtcSession *s) {
    if (!s) return;
    pthread_mutex_lock(&s->lock);
    s->closing = 1;
    pthread_cond_broadcast(&s->cond);
    pthread_mutex_unlock(&s->lock);
    if (s->pipeline) {
        g_api.gst_element_set_state(s->pipeline, 1);
        g_api.gst_object_unref(s->pipeline);
        s->pipeline = NULL;
        s->webrtc = NULL;
    }
    if (s->control_channel && s->channel_control_owned) g_api.g_object_unref(s->control_channel);
    if (s->input_channel && s->channel_input_owned) g_api.g_object_unref(s->input_channel);
    s->control_channel = NULL;
    s->input_channel = NULL;
    EventNode *node = s->head;
    while (node) {
        EventNode *next = node->next;
        pws_webrtc_event_free(&node->event);
        free(node);
        node = next;
    }
    pthread_mutex_destroy(&s->lock);
    pthread_cond_destroy(&s->cond);
    free(s);
}

int pws_webrtc_set_remote_sdp(PwsWebrtcSession *s, const char *sdp_text, int is_offer) {
    if (!s || !sdp_text) return -1;
    void *sdp = NULL;
    g_api.gst_sdp_message_new(&sdp);
    if (!sdp) return -2;
    if (g_api.gst_sdp_message_parse_buffer((const uint8_t *)sdp_text, (uint32_t)strlen(sdp_text), sdp) != 0) {
        g_api.gst_sdp_message_free(sdp);
        return -3;
    }
    void *sd = g_api.gst_webrtc_session_description_new(is_offer ? 1 : 3, sdp);
    if (!sd) {
        g_api.gst_sdp_message_free(sdp);
        return -4;
    }
    void *promise = g_api.gst_promise_new_with_change_func(on_remote_desc_set, s, NULL);
    g_api.g_signal_emit_by_name(s->webrtc, "set-remote-description", sd, promise);
    g_api.gst_webrtc_session_description_free(sd);
    return 0;
}

int pws_webrtc_add_ice(PwsWebrtcSession *s, int mline, const char *candidate) {
    if (!s || !s->webrtc) return -1;
    g_api.g_signal_emit_by_name(s->webrtc, "add-ice-candidate", (unsigned int)mline, candidate ? candidate : "");
    return 0;
}

uint64_t pws_webrtc_rtp_level(PwsWebrtcSession *s, int media) {
    if (!s) return 0;
    void *appsrc = media == 0 ? s->video_src : (media == 1 ? s->audio_src : NULL);
    if (!appsrc || !g_api.gst_app_src_get_level) return 0;
    return (uint64_t)g_api.gst_app_src_get_level(appsrc);
}

int pws_webrtc_push_rtp(PwsWebrtcSession *s, int media, const void *data, size_t size) {
    if (!s || !data || size == 0) return -1;
    void *appsrc = media == 0 ? s->video_src : (media == 1 ? s->audio_src : NULL);
    if (!appsrc) return -2;
    void *buffer = g_api.gst_buffer_new_memdup(data, size);
    if (!buffer) return -3;
    if (size >= 12 && (media == 0 || media == 1)) {
        const unsigned char *raw = (const unsigned char *)data;
        uint32_t ts = ((uint32_t)raw[4] << 24) | ((uint32_t)raw[5] << 16)
            | ((uint32_t)raw[6] << 8) | (uint32_t)raw[7];
        uint32_t clock_rate = media == 0 ? 90000u : 48000u;
        pthread_mutex_lock(&s->lock);
        if (!s->rtp_ts_init[media]) {
            /* Первый RTP timestamp может быть произвольным (абсолютное время
             * сессии); PTS начинаем с 0, иначе appsrc/rtpbin ждёт буферы в
             * далёком будущем и пакеты не доходят до получателя. */
            s->rtp_ts_init[media] = 1;
            s->rtp_last_ts[media] = ts;
            s->rtp_ext_ts[media] = 0;
        } else {
            s->rtp_ext_ts[media] += (uint32_t)(ts - s->rtp_last_ts[media]);
            s->rtp_last_ts[media] = ts;
        }
        uint64_t pts = s->rtp_ext_ts[media] * 1000000000ull / clock_rate;
        pthread_mutex_unlock(&s->lock);
        PwsGstBuffer *b = (PwsGstBuffer *)buffer;
        b->pts = pts;
        b->dts = pts;
        b->duration = 0;
    }
    int flow = g_api.gst_app_src_push_buffer(appsrc, buffer);
    return flow >= 0 ? 0 : -4;
}

int pws_webrtc_channel_send(PwsWebrtcSession *s, int channel, const void *data, size_t size) {
    if (!s || !data || size == 0) return -1;
    void *ch = channel == 0 ? s->control_channel : (channel == 1 ? s->input_channel : NULL);
    if (!ch) return -2;
    void *bytes = g_api.g_bytes_new(data, size);
    if (!bytes) return -3;
    void *error = NULL;
    int ok = g_api.gst_webrtc_data_channel_send_data_full(ch, bytes, &error);
    g_api.g_bytes_unref(bytes);
    if (error) g_api.g_error_free(error);
    return ok ? 0 : -4;
}

int pws_webrtc_channel_state(PwsWebrtcSession *s, int channel) {
    if (!s) return -1;
    void *ch = channel == 0 ? s->control_channel : (channel == 1 ? s->input_channel : NULL);
    if (!ch) return -1;
    int ready = 0;
    /* GstWebRTCDataChannelState: 1 connecting, 2 open, 3 closing, 4 closed. */
    g_api.g_object_get(ch, "ready-state", &ready, NULL);
    return ready;
}

void pws_webrtc_set_latency(PwsWebrtcSession *s, uint32_t latency_ms) {
    if (s && s->webrtc) g_api.g_object_set(s->webrtc, "latency", (unsigned int)latency_ms, NULL);
}

void pws_webrtc_get_metrics(PwsWebrtcSession *s, PwsWebrtcMetrics *out) {
    if (!s || !out) return;
    pthread_mutex_lock(&s->lock);
    *out = s->metrics;
    pthread_mutex_unlock(&s->lock);
}

int pws_webrtc_connection_state(PwsWebrtcSession *s) {
    if (!s) return -1;
    pthread_mutex_lock(&s->lock);
    int state = s->metrics.connection_state;
    pthread_mutex_unlock(&s->lock);
    return state;
}
