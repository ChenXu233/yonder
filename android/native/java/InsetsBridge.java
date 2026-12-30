package cool.cnb.yonder;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.Context;
import android.graphics.Rect;
import android.os.Build;
import android.view.DisplayCutout;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsAnimation;

import java.util.List;

/**
 * Static window-insets bridge for decorView. Outer class constant pool intentionally only
 * references API 20/28-safe types ({@link WindowInsets}, View, Rect, DisplayCutout); every
 * API 29/30 class (android.graphics.Insets, WindowInsets.Type, WindowInsetsAnimation) lives
 * strictly inside version-gated inner classes so ART on API 28 can verify the outer class.
 */
public final class InsetsBridge {
    private static volatile float[] snapshot = new float[24];
    private static volatile Reader reader;
    private static volatile WindowInsets lastInsets;
    private static volatile Context appContext;
    private static volatile boolean animating;
    private static volatile float legacyImeBottom;

    private InsetsBridge() {
    }

    private static native void nativeInsetsWake();

    private static void wakeNative() {
        try {
            nativeInsetsWake();
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    private interface Reader {
        float[] read(WindowInsets in, Context ctx);
    }

    private interface AnimCallback {
        void onInsets(WindowInsets in);
    }

    @SuppressWarnings("deprecation")
    static class BaseReader implements Reader {
        @Override
        public float[] read(WindowInsets in, Context ctx) {
            float[] out = new float[24];
            if (in != null) {
                out[4] = in.getSystemWindowInsetLeft();
                out[5] = in.getSystemWindowInsetTop();
                out[6] = in.getSystemWindowInsetRight();
                out[7] = in.getSystemWindowInsetBottom();
                writeCutout(in, out);
            }
            float ime = InsetsBridge.legacyImeBottom;
            boolean imeVisible = ime > 1f;
            if (imeVisible) {
                out[3] = ime;
            }
            out[22] = imeVisible ? 1f : 0f;
            InsetsBridge.fillScale(out, ctx);
            return out;
        }

        protected void writeCutout(WindowInsets in, float[] out) {
            DisplayCutout cutout = in.getDisplayCutout();
            if (cutout != null) {
                out[8] = cutout.getSafeInsetLeft();
                out[9] = cutout.getSafeInsetTop();
                out[10] = cutout.getSafeInsetRight();
                out[11] = cutout.getSafeInsetBottom();
            }
        }
    }

    @TargetApi(29)
    static final class Api29Reader extends BaseReader {
        @Override
        public float[] read(WindowInsets in, Context ctx) {
            float[] out = super.read(in, ctx);
            if (in != null && Build.VERSION.SDK_INT >= 29) {
                android.graphics.Insets g = in.getSystemGestureInsets();
                out[12] = g.left;
                out[13] = g.top;
                out[14] = g.right;
                out[15] = g.bottom;
                android.graphics.Insets m = in.getMandatorySystemGestureInsets();
                out[16] = m.left;
                out[17] = m.top;
                out[18] = m.right;
                out[19] = m.bottom;
            }
            return out;
        }
    }

    @TargetApi(30)
    static final class Api30Reader extends BaseReader {
        @Override
        public float[] read(WindowInsets in, Context ctx) {
            float[] out = new float[24];
            if (in != null && Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets sb = in.getInsets(WindowInsets.Type.systemBars());
                out[4] = sb.left;
                out[5] = sb.top;
                out[6] = sb.right;
                out[7] = sb.bottom;

                android.graphics.Insets g = in.getInsets(WindowInsets.Type.systemGestures());
                out[12] = g.left;
                out[13] = g.top;
                out[14] = g.right;
                out[15] = g.bottom;

                android.graphics.Insets mg = in.getInsets(WindowInsets.Type.mandatorySystemGestures());
                out[16] = mg.left;
                out[17] = mg.top;
                out[18] = mg.right;
                out[19] = mg.bottom;

                if (in.isVisible(WindowInsets.Type.ime())) {
                    android.graphics.Insets im = in.getInsets(WindowInsets.Type.ime());
                    out[0] = im.left;
                    out[1] = im.top;
                    out[2] = im.right;
                    out[3] = im.bottom;
                    out[22] = 1f;
                } else {
                    out[0] = 0f;
                    out[1] = 0f;
                    out[2] = 0f;
                    out[3] = 0f;
                    out[22] = 0f;
                }
                writeCutout(in, out);
            }
            InsetsBridge.fillScale(out, ctx);
            return out;
        }
    }

    @TargetApi(30)
    static final class Api30 {
        static void attachAnim(View v, final AnimCallback cb) {
            if (v == null) {
                return;
            }
            v.setWindowInsetsAnimationCallback(new WindowInsetsAnimation.Callback(
                    WindowInsetsAnimation.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
                @Override
                public WindowInsets onProgress(WindowInsets in, List<WindowInsetsAnimation> animations) {
                    if (cb != null) {
                        cb.onInsets(in);
                    }
                    return in;
                }

                @Override
                public void onEnd(WindowInsetsAnimation animation) {
                    if (cb != null) {
                        cb.onInsets(null);
                    }
                }
            });
        }

        static void detachAnim(View v) {
            if (v != null) {
                v.setWindowInsetsAnimationCallback(null);
            }
        }
    }

    public static void attach(final Activity activity) {
        if (activity == null || activity.getWindow() == null) {
            return;
        }
        Context app = activity.getApplicationContext();
        final Context ctx = app != null ? app : activity;
        appContext = ctx;
        if (Build.VERSION.SDK_INT >= 30) {
            reader = new Api30Reader();
        } else if (Build.VERSION.SDK_INT >= 29) {
            reader = new Api29Reader();
        } else {
            reader = new BaseReader();
        }
        final View decor = activity.getWindow().getDecorView();
        if (decor == null) {
            return;
        }
        animating = false;
        Runnable work = new Runnable() {
            @Override
            public void run() {
                try {
                    attachOnUi(activity, decor);
                } catch (Throwable ignored) {
                }
            }
        };
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            work.run();
        } else {
            try {
                activity.runOnUiThread(work);
            } catch (Throwable ignored) {
            }
        }
    }

    private static void attachOnUi(Activity activity, final View decor) {
        if (decor == null) {
            return;
        }
        decor.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override
            public WindowInsets onApplyWindowInsets(View v, WindowInsets in) {
                lastInsets = in;
                if (Build.VERSION.SDK_INT < 30) {
                    legacyImeBottom = computeLegacyImeBottom(v, in);
                }
                publish(in);
                return in; // never consume: framework keeps default dispatch to children
            }
        });
        if (Build.VERSION.SDK_INT >= 30) {
            Api30.attachAnim(decor, new AnimCallback() {
                @Override
                public void onInsets(WindowInsets in) {
                    if (in != null) {
                        animating = true;
                        lastInsets = in;
                        publish(in);
                    } else {
                        animating = false;
                        WindowInsets last = lastInsets;
                        if (last != null) {
                            publish(last);
                        } else {
                            float[] cur = snapshot.clone();
                            cur[23] = 0f;
                            snapshot = cur;
                        }
                    }
                }
            });
        }
        WindowInsets root = decor.getRootWindowInsets();
        if (root != null) {
            lastInsets = root;
            if (Build.VERSION.SDK_INT < 30) {
                legacyImeBottom = computeLegacyImeBottom(decor, root);
            }
            publish(root);
        }
        decor.requestApplyInsets();
    }

    public static float[] snapshot() {
        float[] cur = snapshot;
        float[] out = cur != null ? cur.clone() : new float[24];
        fillScale(out, appContext);
        out[23] = animating ? 1f : 0f;
        return out;
    }

    public static void requestApplyInsets(final Activity activity) {
        if (activity == null || activity.getWindow() == null) {
            return;
        }
        final View decor = activity.getWindow().getDecorView();
        if (decor == null) {
            return;
        }
        Runnable work = new Runnable() {
            @Override
            public void run() {
                try {
                    decor.requestApplyInsets();
                } catch (Throwable ignored) {
                }
            }
        };
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            work.run();
        } else {
            try {
                activity.runOnUiThread(work);
            } catch (Throwable ignored) {
            }
        }
    }

    public static void detach(Activity activity) {
        if (activity != null && activity.getWindow() != null) {
            final View decor = activity.getWindow().getDecorView();
            if (decor != null) {
                Runnable work = new Runnable() {
                    @Override
                    public void run() {
                        try {
                            if (Build.VERSION.SDK_INT >= 30) {
                                Api30.detachAnim(decor);
                            }
                            decor.setOnApplyWindowInsetsListener(null);
                        } catch (Throwable ignored) {
                        }
                    }
                };
                try {
                    if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                        work.run();
                    } else {
                        activity.runOnUiThread(work);
                    }
                } catch (Throwable ignored) {
                }
            }
        }
        animating = false;
        lastInsets = null;
        legacyImeBottom = 0f;
        reader = null;
        float[] fresh = new float[24];
        fillScale(fresh, appContext);
        snapshot = fresh;
    }

    private static void publish(WindowInsets in) {
        Reader r = reader;
        if (r == null || in == null) {
            return;
        }
        float[] next = r.read(in, appContext);
        next[23] = animating ? 1f : 0f;
        snapshot = next;
        wakeNative();
    }

    private static void fillScale(float[] out, Context ctx) {
        float density = 1f;
        float fontScale = 1f;
        if (ctx != null && ctx.getResources() != null) {
            density = ctx.getResources().getDisplayMetrics().density;
            fontScale = ctx.getResources().getConfiguration().fontScale;
        }
        out[20] = density > 0f ? density : 1f;
        out[21] = fontScale > 0f ? fontScale : 1f;
    }

    @SuppressWarnings("deprecation")
    private static float computeLegacyImeBottom(View view, WindowInsets in) {
        if (view == null) {
            return 0f;
        }
        Rect visible = new Rect();
        view.getWindowVisibleDisplayFrame(visible);
        int rootH = view.getHeight();
        if (rootH <= 0 && view.getRootView() != null) {
            rootH = view.getRootView().getHeight();
        }
        int systemBottom = in != null ? in.getSystemWindowInsetBottom() : 0;
        float occ = rootH - visible.bottom - systemBottom;
        if (occ < 0f) {
            occ = 0f;
        }
        float density = view.getResources().getDisplayMetrics().density;
        return occ > density * 16f ? occ : 0f;
    }
}
