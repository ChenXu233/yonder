package cool.cnb.yonder;

import android.content.Context;
import android.media.AudioManager;
import android.util.Log;

/** Media audio focus for remote desktop sound, without a UI thread callback into Rust. */
public final class AudioBridge {
    private static final String TAG = "Yonder";
    private static AudioManager.OnAudioFocusChangeListener listener;

    private AudioBridge() {}

    public static synchronized boolean requestFocus(Context context) {
        try {
            AudioManager manager = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            if (manager == null) return false;
            if (listener == null) {
                listener = new AudioManager.OnAudioFocusChangeListener() {
                    @Override public void onAudioFocusChange(int focusChange) {
                        Log.i(TAG, "audio focus change: " + focusChange);
                    }
                };
            }
            int result = manager.requestAudioFocus(listener, AudioManager.STREAM_MUSIC, AudioManager.AUDIOFOCUS_GAIN);
            return result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
        } catch (Throwable error) {
            Log.w(TAG, "requestAudioFocus failed", error);
            return false;
        }
    }

    public static synchronized void abandonFocus(Context context) {
        try {
            AudioManager manager = (AudioManager) context.getSystemService(Context.AUDIO_SERVICE);
            if (manager != null && listener != null) manager.abandonAudioFocus(listener);
        } catch (Throwable error) {
            Log.w(TAG, "abandonAudioFocus failed", error);
        }
    }
}
