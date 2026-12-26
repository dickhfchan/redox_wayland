/* redoxaudiosink: GStreamer's sound output on Redox.
 *
 * audiod mixes what programs write to /scheme/audio: 16 bit stereo at 44.1 kHz. A write
 * waits while audiod still holds HANDLE_FRAMES or more of this program's sound.
 */
#include <errno.h>
#include <fcntl.h>
#include <gst/audio/gstaudiosink.h>
#include <gst/gst.h>
#include <unistd.h>

#define DEVICE "/scheme/audio"
#define FRAME_BYTES 4
/* audiod's and the drivers' sizes (audiod/src/lib.rs in base) */
#define CHUNK_FRAMES 512
#define HANDLE_FRAMES 2048
#define DRIVER_FRAMES (3 * CHUNK_FRAMES)

#define GST_TYPE_REDOX_AUDIO_SINK (gst_redox_audio_sink_get_type())
G_DECLARE_FINAL_TYPE(GstRedoxAudioSink, gst_redox_audio_sink, GST, REDOX_AUDIO_SINK, GstAudioSink)

struct _GstRedoxAudioSink {
    GstAudioSink parent;
    int fd;
    guint64 written; /* frames */
};

G_DEFINE_TYPE(GstRedoxAudioSink, gst_redox_audio_sink, GST_TYPE_AUDIO_SINK)

static GstStaticPadTemplate sink_template = GST_STATIC_PAD_TEMPLATE("sink", GST_PAD_SINK, GST_PAD_ALWAYS,
    GST_STATIC_CAPS("audio/x-raw, format=(string)S16LE, layout=(string)interleaved, "
                    "rate=(int)44100, channels=(int)2"));

static gboolean sink_open(GstAudioSink *base)
{
    GstRedoxAudioSink *sink = GST_REDOX_AUDIO_SINK(base);
    sink->fd = open(DEVICE, O_WRONLY | O_CLOEXEC);
    if (sink->fd < 0) {
        GST_ELEMENT_ERROR(sink, RESOURCE, OPEN_WRITE, ("There is no sound output."),
            (DEVICE ": %s", g_strerror(errno)));
        return FALSE;
    }
    return TRUE;
}

static gboolean sink_close(GstAudioSink *base)
{
    GstRedoxAudioSink *sink = GST_REDOX_AUDIO_SINK(base);
    close(sink->fd);
    sink->fd = -1;
    return TRUE;
}

static gboolean sink_prepare(GstAudioSink *base, GstAudioRingBufferSpec *spec)
{
    GST_REDOX_AUDIO_SINK(base)->written = 0;
    spec->segsize = CHUNK_FRAMES * FRAME_BYTES;
    spec->segtotal = 16;
    return TRUE;
}

static gboolean sink_unprepare(GstAudioSink *base)
{
    (void)base;
    return TRUE;
}

static gint sink_write(GstAudioSink *base, gpointer data, guint length)
{
    GstRedoxAudioSink *sink = GST_REDOX_AUDIO_SINK(base);
    ssize_t n;
    do
        n = write(sink->fd, data, length);
    while (n < 0 && errno == EINTR);
    if (n < 0) {
        GST_ELEMENT_ERROR(sink, RESOURCE, WRITE, ("The sound output stopped."),
            (DEVICE ": %s", g_strerror(errno)));
        return -1;
    }
    sink->written += n / FRAME_BYTES;
    return n;
}

/* Frames written and not heard yet. audiod does not tell; while sound is played its buffers
 * are full, as writes only wait for room in them. */
static guint sink_delay(GstAudioSink *base)
{
    return MIN(GST_REDOX_AUDIO_SINK(base)->written, HANDLE_FRAMES + DRIVER_FRAMES);
}

static void sink_reset(GstAudioSink *base)
{
    (void)base; /* what audiod holds is played in less than 0.1 s */
}

static void gst_redox_audio_sink_class_init(GstRedoxAudioSinkClass *class)
{
    GstElementClass *element = GST_ELEMENT_CLASS(class);
    GstAudioSinkClass *sink = GST_AUDIO_SINK_CLASS(class);
    gst_element_class_add_static_pad_template(element, &sink_template);
    /* autoaudiosink, which playbin uses, looks for this class */
    gst_element_class_set_static_metadata(element, "Redox audio sink", "Sink/Audio",
        "Plays sound through audiod", "redox_wayland");
    sink->open = sink_open;
    sink->close = sink_close;
    sink->prepare = sink_prepare;
    sink->unprepare = sink_unprepare;
    sink->write = sink_write;
    sink->delay = sink_delay;
    sink->reset = sink_reset;
}

static void gst_redox_audio_sink_init(GstRedoxAudioSink *sink)
{
    sink->fd = -1;
}

static gboolean plugin_init(GstPlugin *plugin)
{
    return gst_element_register(plugin, "redoxaudiosink", GST_RANK_PRIMARY + 1, GST_TYPE_REDOX_AUDIO_SINK);
}

#define PACKAGE "gst-redoxaudio"
GST_PLUGIN_DEFINE(GST_VERSION_MAJOR, GST_VERSION_MINOR, redoxaudio, "Sound output for Redox", plugin_init,
    "1.0", "LGPL", PACKAGE, "https://github.com/dickhfchan/redox_wayland")
