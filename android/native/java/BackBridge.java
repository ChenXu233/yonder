package cool.cnb.yonder;

import android.app.Activity;
import android.os.Build;
import android.window.OnBackAnimationCallback;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Predictive Back / Back-to-front bridge owned by Rust (W-03).
 *
 * <p>Outer fields and public signatures deliberately use {@link Object} for the
 * dispatcher and callback so loading this class on Android 12 and below never
 * resolves API 33+ types. Only {@link Callback33} and {@link Callback34} mention
 * API 33+/34+ types and are only instantiated on those releases.
 *
 * <p>Wire protocol from {@link #poll()} (newline separated):
 * <pre>
 * s:&lt;edge&gt;            predictive gesture started (0 = left, 1 = right)
 * p:&lt;permille&gt;:&lt;edge&gt; gesture progress in thousandths (0..1000)
 * c                      gesture cancelled (commit nothing)
 * i                      committed Back invocation (also the API 33 signal)
 * </pre>
 */
public final class BackBridge {
    private static final int PRIORITY_DEFAULT_VALUE = 0;
    private static final int PRIORITY_OVERLAY_VALUE = 1000000;

    private volatile Activity activity;
    private final Object dispatcher;
    private final Object callback;

    private final ConcurrentLinkedQueue<String> events = new ConcurrentLinkedQueue<>();

    private volatile boolean desiredEnabled;
    private volatile boolean desiredOverlay;
    private volatile boolean gestureActive;
    private volatile boolean released;

    // Touched on the UI thread only.
    private boolean registered;
    private int registeredPriority = -1;

    public BackBridge(Activity activity) {
        this.activity = activity;
        Object disp = null;
        Object cb = null;
        if (Build.VERSION.SDK_INT >= 34) {
            disp = activity.getOnBackInvokedDispatcher();
            cb = new Callback34(this);
        } else if (Build.VERSION.SDK_INT >= 33) {
            disp = activity.getOnBackInvokedDispatcher();
            cb = new Callback33(this);
        }
        this.dispatcher = disp;
        this.callback = cb;
    }

    /** Update desired registration state; applied idempotently on the UI thread. */
    public void configure(boolean enabled, boolean overlay) {
        desiredEnabled = enabled;
        desiredOverlay = overlay;
        Activity a = activity;
        if (a != null && !released) {
            a.runOnUiThread(this::applyRegistration);
        }
    }

    /** Drain queued protocol lines. Safe to call from any thread. */
    public String poll() {
        List<String> batch = new ArrayList<>();
        String line;
        while ((line = events.poll()) != null) {
            if (!line.isEmpty()) batch.add(line);
        }
        if (batch.isEmpty()) return "";
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < batch.size(); i++) {
            if (i > 0) sb.append('\n');
            sb.append(batch.get(i));
        }
        return sb.toString();
    }

    /** Explicitly move the whole task to background without finishing Activity. */
    public void moveTaskToBack() {
        Activity a = activity;
        if (a != null) {
            a.runOnUiThread(() -> a.moveTaskToBack(true));
        }
    }

    /** Unregister callback and drop Activity reference. Safe to call more than once. */
    public void release() {
        if (released) return;
        released = true;
        desiredEnabled = false;
        events.clear();
        Activity a = activity;
        activity = null;
        if (a != null) {
            a.runOnUiThread(this::unregisterOnUiThread);
        } else {
            unregisterOnUiThread();
        }
    }

    private void applyRegistration() {
        if (Build.VERSION.SDK_INT < 33 || dispatcher == null || callback == null) {
            return;
        }
        // Never rip the callback out from under an in-flight predictive gesture.
        // Gesture end (invoked or cancelled) calls applyRegistration again.
        if (gestureActive) {
            return;
        }
        try {
            OnBackInvokedDispatcher d = (OnBackInvokedDispatcher) dispatcher;
            OnBackInvokedCallback cb = (OnBackInvokedCallback) callback;
            int wantPriority = desiredOverlay ? PRIORITY_OVERLAY_VALUE : PRIORITY_DEFAULT_VALUE;
            boolean wantRegistered = desiredEnabled && !released;
            if (registered && (!wantRegistered || registeredPriority != wantPriority)) {
                d.unregisterOnBackInvokedCallback(cb);
                registered = false;
                registeredPriority = -1;
            }
            if (!registered && wantRegistered) {
                d.registerOnBackInvokedCallback(wantPriority, cb);
                registered = true;
                registeredPriority = wantPriority;
            }
        } catch (Throwable ignored) {
        }
    }

    private void unregisterOnUiThread() {
        if (Build.VERSION.SDK_INT < 33 || dispatcher == null || callback == null) {
            return;
        }
        try {
            if (registered) {
                ((OnBackInvokedDispatcher) dispatcher)
                        .unregisterOnBackInvokedCallback((OnBackInvokedCallback) callback);
                registered = false;
                registeredPriority = -1;
            }
        } catch (Throwable ignored) {
        }
    }

    private void emit(String line) {
        events.offer(line);
        try {
            nativeWake();
        } catch (Throwable ignored) {
        }
    }

    private void onInvoke() {
        gestureActive = false;
        emit("i");
        applyRegistration();
    }

    private native void nativeWake();

    static final class Callback33 implements OnBackInvokedCallback {
        private final BackBridge owner;

        Callback33(BackBridge owner) {
            this.owner = owner;
        }

        @Override public void onBackInvoked() {
            owner.onInvoke();
        }
    }

    static final class Callback34 implements OnBackAnimationCallback {
        private final BackBridge owner;

        Callback34(BackBridge owner) {
            this.owner = owner;
        }

        @Override public void onBackStarted(android.window.BackEvent backEvent) {
            owner.gestureActive = true;
            owner.emit("s:" + backEvent.getSwipeEdge());
        }

        @Override public void onBackProgressed(android.window.BackEvent backEvent) {
            int permille = Math.round(backEvent.getProgress() * 1000.0f);
            if (permille < 0) permille = 0;
            if (permille > 1000) permille = 1000;
            owner.emit("p:" + permille + ":" + backEvent.getSwipeEdge());
        }

        @Override public void onBackCancelled() {
            owner.gestureActive = false;
            owner.emit("c");
            owner.applyRegistration();
        }

        @Override public void onBackInvoked() {
            owner.onInvoke();
        }
    }
}
