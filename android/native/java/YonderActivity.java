package cool.cnb.yonder;

import android.app.Activity;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;

import java.util.Queue;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * The app's entry Activity (manifest {@code android:name}).
 *
 * <p>{@code build.rs} compiles every {@code java/*.java} with {@code javac
 * --release 8} and runs D8 into {@code OUT_DIR/classes.dex}. The packaging step
 * places that dex at the APK zip root as {@code classes.dex}, so Android's
 * {@code PathClassLoader} can instantiate this class before native code runs.
 *
 * <p>Division of labour with other bridges:
 * <ul>
 *   <li>Cold-start link: read once by Rust via {@link Activity#getIntent()}
 *       ({@code Native::launch_link}). It is deliberately NOT enqueued in
 *       {@link #onCreate} so it is never delivered twice.</li>
 *   <li>Warm-start link ({@code singleTask} re-delivery): {@link #onNewIntent}
 *       enqueues the data string into {@link #DEEP_LINKS}; Rust drains it with
 *       {@link #pollDeepLink()} from the UI loop.</li>
 *   <li>Back gesture (W-03): handled by the separate {@code BackBridge.java}
 *       attached to {@code OnBackInvokedDispatcher}; no Back callback lives in
 *       this class.</li>
 * </ul>
 *
 * <p>All {@code setWindow*} helpers are safe to call from any thread (including
 * Rust JNI threads): they hop to the UI thread via {@link Activity#runOnUiThread}
 * and tolerate a null activity or window.
 */
public class YonderActivity extends android.app.NativeActivity {
    /** {@code SOFT_INPUT_ADJUST_NOTHING} (0x30) OR-ed with {@code SOFT_INPUT_STATE_UNSPECIFIED} (0x00). */
    private static final int SOFT_INPUT_MODE_NONE = 48;

    /**
     * URLs delivered to an already-running activity, in arrival order.
     * Thread-safe: Android delivers {@code onNewIntent} on the UI thread while
     * native code polls from its event-loop thread.
     */
    private static final Queue<String> DEEP_LINKS = new ConcurrentLinkedQueue<>();

    /**
     * Pop and return the oldest queued deep-link URL, or {@code null} when the
     * queue is empty. Never returns an empty string (empty strings are never
     * enqueued).
     */
    public static String pollDeepLink() {
        return DEEP_LINKS.poll();
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // AOSP NativeActivity.onCreate forces SOFT_INPUT_ADJUST_RESIZE. Resizing
        // the surface when the soft keyboard opens shifts remote-desktop touch
        // coordinates; local fields avoid the keyboard via W-09 insets instead.
        getWindow().setSoftInputMode(SOFT_INPUT_MODE_NONE);
        // Cold-start Intent is read once by Rust through getIntent(). Do not
        // offer it to DEEP_LINKS here, or the launch link would apply twice.
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // Keep Activity.getIntent() in sync with the latest Intent. Rust polls
        // links from DEEP_LINKS only (never repeatedly from getIntent()).
        setIntent(intent);
        if (intent != null) {
            String data = intent.getDataString();
            if (data != null && !data.isEmpty()) {
                DEEP_LINKS.offer(data);
            }
        }
    }

    /**
     * Hide or restore the status and navigation bars.
     *
     * <p>API 30+ uses {@link WindowInsetsController} with transient-swipe
     * behaviour when immersing and default behaviour when restoring. API 28-29
     * (and any null controller fallback) uses {@code systemUiVisibility} flags.
     * Callers should call this on state edges, not blindly on every frame.
     */
    public static void setWindowImmersive(final Activity activity, final boolean immersive) {
        if (activity == null) {
            return;
        }
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                Window window = activity.getWindow();
                if (window == null) {
                    return;
                }
                if (Build.VERSION.SDK_INT >= 30) {
                    WindowInsetsController controller = window.getInsetsController();
                    if (controller != null) {
                        controller.setSystemBarsBehavior(immersive
                                ? WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                                : WindowInsetsController.BEHAVIOR_DEFAULT);
                        int systemBars = WindowInsets.Type.systemBars();
                        if (immersive) {
                            controller.hide(systemBars);
                        } else {
                            controller.show(systemBars);
                        }
                        return;
                    }
                }
                // 0x1706: IMMERSIVE_STICKY (0x1000) | LAYOUT_STABLE (0x100)
                // | LAYOUT_HIDE_NAVIGATION (0x200) | LAYOUT_FULLSCREEN (0x400)
                // | HIDE_NAVIGATION (0x2) | FULLSCREEN (0x4).
                int immersiveFlags = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_FULLSCREEN;
                window.getDecorView().setSystemUiVisibility(immersive ? immersiveFlags : 0);
            }
        });
    }

    /**
     * Set or clear {@code FLAG_KEEP_SCREEN_ON} on the activity window. Prefer
     * calling this only on state edges rather than every frame.
     */
    public static void setWindowKeepScreenOn(final Activity activity, final boolean keepOn) {
        if (activity == null) {
            return;
        }
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                Window window = activity.getWindow();
                if (window == null) {
                    return;
                }
                if (keepOn) {
                    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                } else {
                    window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                }
            }
        });
    }
}
