package cool.cnb.yonder;

import android.app.Activity;
import android.content.Context;
import android.graphics.Color;
import android.text.Editable;
import android.text.InputFilter;
import android.text.Spannable;
import android.text.Spanned;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.text.method.PasswordTransformationMethod;
import android.text.method.SingleLineTransformationMethod;
import android.util.TypedValue;
import android.view.ActionMode;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.Menu;
import android.view.MenuItem;
import android.view.MotionEvent;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.view.autofill.AutofillManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Native EditText overlay hosted directly inside the Activity content FrameLayout.
 * Instances are created and held by Rust (never referenced from static fields) and
 * communicate through a pull-based event queue: every event is {@code type + "\t" + id}.
 */
public class FieldOverlay {
    private volatile Activity activity;
    private volatile FrameLayout content;
    private volatile android.view.WindowManager windowManager;
    private final InputMethodManager imm;
    private final float density;
    private float baseLeftPx;
    private float baseTopPx;
    private final ConcurrentLinkedQueue<String> events = new ConcurrentLinkedQueue<>();
    private final java.util.concurrent.ConcurrentHashMap<String, String> textMirror =
            new java.util.concurrent.ConcurrentHashMap<>();
    private final java.util.concurrent.ConcurrentHashMap<String, Integer> selStartMirror =
            new java.util.concurrent.ConcurrentHashMap<>();
    /** Insertion order is preserved and drives IME_ACTION_NEXT traversal. */
    private final LinkedHashMap<String, Item> items = new LinkedHashMap<>();
    private final HashSet<String> frameIds = new HashSet<>();

    private boolean prevImeVisible;
    private long lastFocusGrantMs;

    private static final class Item {
        final OverlayEditText view;
        final FrameLayout holder;
        final android.view.WindowManager.LayoutParams lp;
        final String fieldId;
        boolean addedToWm;
        boolean reportedFocus;
        boolean suppressFocus;
        boolean allowFocus;
        boolean focusableWindow;
        long focusGen;
        Object backCallback;
        long lastToken;
        int appliedInputType = Integer.MIN_VALUE;
        int appliedImeOptions = Integer.MIN_VALUE;
        boolean passwordMode;
        boolean showPassword;
        boolean visualInitialized;

        Item(OverlayEditText view, int width, int height, FieldOverlay owner) {
            this.view = view;
            this.fieldId = view.fieldId;
            this.holder = new HolderLayout(view.getContext(), owner, this.fieldId);
            this.holder.setBackgroundColor(Color.TRANSPARENT);
            this.holder.setFocusable(false);
            this.holder.setFocusableInTouchMode(false);
            this.holder.setDescendantFocusability(android.view.ViewGroup.FOCUS_AFTER_DESCENDANTS);
            this.holder.addView(view, new FrameLayout.LayoutParams(
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT));
            // Every panel stays FLAG_NOT_TOUCH_MODAL so touches outside its small
            // field rect always reach egui (native input queue) or other fields.
            // FLAG_NOT_FOCUSABLE is held by default so panels never steal window
            // focus / Back routing from YonderActivity, and is cleared only on
            // the single field that is actively serving the soft keyboard.
            this.lp = new android.view.WindowManager.LayoutParams(
                    Math.max(1, width), Math.max(1, height),
                    android.view.WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    android.view.WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                            | android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | android.view.WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
                    android.graphics.PixelFormat.TRANSLUCENT);
            this.lp.gravity = Gravity.TOP | Gravity.LEFT;
            this.lp.softInputMode = android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING
                    | android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_UNCHANGED;
            this.addedToWm = false;
            this.lastToken = Long.MIN_VALUE;
        }
    }

    static class OverlayEditText extends EditText {
        final FieldOverlay owner;
        final String fieldId;
        volatile boolean internalSet;
        volatile boolean passwordMode;
        android.view.inputmethod.InputConnection activeBase;

        @Override
        public android.view.inputmethod.InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            final android.view.inputmethod.InputConnection base = super.onCreateInputConnection(outAttrs);
            activeBase = base;
            if (base == null) {
                return null;
            }
            return new android.view.inputmethod.InputConnectionWrapper(base, true) {
                @Override
                public boolean performEditorAction(int action) {
                    if (OverlayEditText.this.runImeAction(action)) {
                        return true;
                    }
                    return super.performEditorAction(action);
                }
            };
        }

        OverlayEditText(FieldOverlay owner, String fieldId, Context context) {
            super(context);
            this.owner = owner;
            this.fieldId = fieldId;
            setSingleLine(true);
            setHorizontallyScrolling(true);
            setBackgroundColor(Color.TRANSPARENT);
            setIncludeFontPadding(false);
            setSaveEnabled(false);
            setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
            setShowSoftInputOnFocus(true);

            InputFilter[] original = getFilters();
            InputFilter[] merged = original != null
                    ? Arrays.copyOf(original, original.length + 1)
                    : new InputFilter[1];
            merged[merged.length - 1] = new InputFilter() {
                @Override
                public CharSequence filter(CharSequence source, int start, int end,
                                           Spanned dest, int dstart, int dend) {
                    if (internalSet || source == null || start >= end) {
                        return null;
                    }
                    for (int i = start; i < end; i++) {
                        char c = source.charAt(i);
                        if (c == '\n' || c == '\r') {
                            // Reject the insertion (do not rewrite newline to space) and notify Rust.
                            owner.postEvent("newline_paste\t" + OverlayEditText.this.fieldId);
                            return "";
                        }
                    }
                    return null;
                }
            };
            setFilters(merged);

            ActionMode.Callback blockCutCopy = new ActionMode.Callback() {
                @Override
                public boolean onCreateActionMode(ActionMode mode, Menu menu) {
                    stripCutCopy(menu);
                    return true;
                }

                @Override
                public boolean onPrepareActionMode(ActionMode mode, Menu menu) {
                    stripCutCopy(menu);
                    return true;
                }

                @Override
                public boolean onActionItemClicked(ActionMode mode, MenuItem item) {
                    return false; // default handling still goes through onTextContextMenuItem
                }

                @Override
                public void onDestroyActionMode(ActionMode mode) {
                }

                private void stripCutCopy(Menu menu) {
                    if (passwordMode && menu != null) {
                        menu.removeItem(android.R.id.cut);
                        menu.removeItem(android.R.id.copy);
                    }
                }
            };
            setCustomSelectionActionModeCallback(blockCutCopy);
            setCustomInsertionActionModeCallback(blockCutCopy);
        }

        @Override
        public void onWindowFocusChanged(boolean hasWindowFocus) {
            super.onWindowFocusChanged(hasWindowFocus);
            notifyPanelWindowFocus(hasWindowFocus);
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public boolean requestFocus(int direction, android.graphics.Rect previouslyFocusedRect) {
            Item it = owner.items.get(fieldId);
            if (it != null && !it.allowFocus) {
                return false;
            }
            return super.requestFocus(direction, previouslyFocusedRect);
        }

        @Override
        public boolean onTextContextMenuItem(int id) {
            if (passwordMode && (id == android.R.id.cut || id == android.R.id.copy
                    || id == android.R.id.copyUrl)) {
                return true;
            }
            return super.onTextContextMenuItem(id);
        }

        private boolean enterKeyDownConsumed;

        boolean runImeAction(int actionId) {
            if (isComposingText(this)) {
                if (activeBase != null) {
                    activeBase.finishComposingText();
                }
                return true;
            }
            if (actionId == EditorInfo.IME_ACTION_NEXT) {
                owner.postEvent("next\t" + fieldId);
                return true;
            }
            if (actionId == EditorInfo.IME_ACTION_DONE || actionId == EditorInfo.IME_ACTION_GO
                    || actionId == EditorInfo.IME_ACTION_SEND || actionId == EditorInfo.IME_ACTION_NONE
                    || actionId == EditorInfo.IME_ACTION_UNSPECIFIED) {
                owner.postEvent("submit\t" + fieldId);
                return true;
            }
            return false;
        }

        private int defaultImeAction() {
            int a = getImeOptions() & EditorInfo.IME_MASK_ACTION;
            return a == 0 ? EditorInfo.IME_ACTION_DONE : a;
        }

        @Override
        public boolean onKeyDown(int keyCode, KeyEvent event) {
            if (passwordMode && event != null && event.isCtrlPressed()
                    && (keyCode == KeyEvent.KEYCODE_C || keyCode == KeyEvent.KEYCODE_X)) {
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_ENTER || keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER) {
                if (isComposingText(this)) {
                    return super.onKeyDown(keyCode, event);
                }
                enterKeyDownConsumed = true;
                return true;
            }
            return super.onKeyDown(keyCode, event);
        }

        @Override
        public boolean onKeyUp(int keyCode, KeyEvent event) {
            if ((keyCode == KeyEvent.KEYCODE_ENTER || keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER)
                    && enterKeyDownConsumed) {
                enterKeyDownConsumed = false;
                runImeAction(defaultImeAction());
                return true;
            }
            return super.onKeyUp(keyCode, event);
        }

        void setPasswordVisual(boolean pwMode, boolean showPassword) {
            int selStart = getSelectionStart();
            int selEnd = getSelectionEnd();
            if (pwMode && !showPassword) {
                setTransformationMethod(PasswordTransformationMethod.getInstance());
            } else if (pwMode && showPassword) {
                // Single-line reveal avoids wrapping without touching inputType (IME stays alive).
                setTransformationMethod(SingleLineTransformationMethod.getInstance());
            } else {
                setTransformationMethod(null);
            }
            restoreSelection(selStart, selEnd);
        }

        void restoreSelection(int selStart, int selEnd) {
            CharSequence text = getText();
            int len = text != null ? text.length() : 0;
            try {
                if (selStart >= 0) {
                    int s = Math.max(0, Math.min(selStart, len));
                    int e = selEnd >= 0 ? Math.max(0, Math.min(selEnd, len)) : s;
                    if (e < s) {
                        e = s;
                    }
                    setSelection(s, e);
                } else {
                    setSelection(len);
                }
            } catch (IndexOutOfBoundsException ignored) {
                setSelection(len);
            }
        }
    }

    public FieldOverlay(final Activity activity) {
        this.activity = activity;
        this.imm = activity != null
                ? (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE)
                : null;
        this.density = activity != null
                ? activity.getResources().getDisplayMetrics().density
                : 1f;
        if (activity == null) {
            return;
        }
        // Rust drives this bridge from its own android_main thread. Window/View
        // state must be resolved and mutated on Android's UI thread, and android_main
        // must NEVER block on a CountDownLatch waiting for main (NativeActivity's
        // main thread can be blocked waiting on android_app native locks held by
        // android_main -> 5s circular wait -> Input ANR). Pure FIFO postUi + mirror maps.
        this.windowManager = activity.getWindowManager();
        postUi(new Runnable() {
            @Override
            public void run() {
                try {
                    if (activity.getWindow() == null) {
                        return;
                    }
                    android.view.View root = activity.getWindow().getDecorView();
                    content = root != null
                            ? (FrameLayout) root.findViewById(android.R.id.content)
                            : null;
                    windowManager = activity.getWindowManager();
                    // Fixed early (never on first typing): ADJUST_NOTHING + STATE_UNCHANGED;
                    // local keyboard avoidance is driven manually from InsetsBridge.
                    activity.getWindow().setSoftInputMode(
                            android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING
                                    | android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_UNCHANGED);
                } catch (Throwable ignored) {
                }
            }
        });
    }

    private static boolean isUiThread() {
        return android.os.Looper.myLooper() == android.os.Looper.getMainLooper();
    }

    /** Fire-and-forget on Android main thread; inline when already on main thread. */
    private void postUi(final Runnable r) {
        Activity a = activity;
        if (a == null || isUiThread()) {
            try {
                r.run();
            } catch (Throwable ignored) {
            }
            return;
        }
        try {
            a.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        r.run();
                    } catch (Throwable ignored) {
                    }
                }
            });
        } catch (Throwable ignored) {
        }
    }

    // No synchronous barriers to the UI thread: beginFrame/upsert/endFrame are all
    // posted in FIFO order from android_main onto the same main Handler queue, so
    // frame atomicity holds without blocking android_main on main.

    private native void nativeWake();
    private static native void nativePanelWindowFocusChanged(boolean focused);

    static void notifyPanelWindowFocus(boolean focused) {
        try {
            nativePanelWindowFocusChanged(focused);
        } catch (Throwable ignored) {
        }
    }

    private void postEvent(String line) {
        events.add(line);
        try {
            nativeWake();
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    public void beginFrame() {
        postUi(new Runnable() {
            @Override
            public void run() {
                beginFrameUi();
            }
        });
    }

    private void beginFrameUi() {
        if (activity == null) {
            return;
        }
        if (content != null) {
            int[] cloc = new int[2];
            content.getLocationInWindow(cloc);
            baseLeftPx = cloc[0] + content.getPaddingLeft();
            baseTopPx = cloc[1] + content.getPaddingTop();
        }
        frameIds.clear();
    }

    public void upsert(final String id, final float x, final float y, final float w, final float h,
                       final String text, final long textToken, final String hint,
                       final String contentDesc, final int inputType, final int imeOptions,
                       final String autofillHint, final boolean passwordMode,
                       final boolean showPassword, final boolean focused, final boolean enabled,
                       final float textSizeSp, final int textColor, final int hintColor) {
        postUi(new Runnable() {
            @Override
            public void run() {
                upsertUi(id, x, y, w, h, text, textToken, hint, contentDesc, inputType, imeOptions,
                        autofillHint, passwordMode, showPassword, focused, enabled, textSizeSp,
                        textColor, hintColor);
            }
        });
    }

    private void upsertUi(String id, float x, float y, float w, float h, String text, long textToken,
                          String hint, String contentDesc, int inputType, int imeOptions,
                          String autofillHint, boolean passwordMode, boolean showPassword,
                          boolean focused, boolean enabled, float textSizeSp,
                          int textColor, int hintColor) {
        if (activity == null || content == null || id == null) {
            return;
        }
        frameIds.add(id);
        android.view.WindowManager wm = windowManager;
        if (wm == null) {
            return;
        }
        Item item = items.get(id);
        boolean created = item == null;
        int left = Math.round(x - baseLeftPx);
        int top = Math.round(y - baseTopPx);
        int width = Math.max(1, Math.round(w));
        int height = Math.max(1, Math.round(h));
        if (created) {
            OverlayEditText view = new OverlayEditText(this, id, activity);
            attachCallbacks(view, id);
            item = new Item(view, width, height, this);
            items.put(id, item);
        }
        final OverlayEditText view = item.view;
        view.passwordMode = passwordMode;

        // 1. Position: host each EditText in its own child panel window so its
        // Java ViewRootImpl surface composites above egui's window surface
        // (NativeContentView shares the main window Surface on modern Android).
        android.view.WindowManager.LayoutParams lp = item.lp;
        boolean geoChanged = !item.addedToWm || lp.width != width || lp.height != height
                || lp.x != left || lp.y != top;
        lp.width = width;
        lp.height = height;
        lp.x = left;
        lp.y = top;
        if (lp.token == null) {
            android.os.IBinder token = content != null ? content.getWindowToken() : null;
            if (token != null) {
                lp.token = token;
            }
        }
        if (geoChanged && lp.token != null) {
            try {
                if (!item.addedToWm) {
                    // Never let ViewRootImpl attach-time initial focus grant focus to
                    // an arbitrary field that the user has not focused.
                    item.holder.setDescendantFocusability(android.view.ViewGroup.FOCUS_BLOCK_DESCENDANTS);
                    try {
                        wm.addView(item.holder, lp);
                    } finally {
                        item.holder.setDescendantFocusability(android.view.ViewGroup.FOCUS_AFTER_DESCENDANTS);
                    }
                    item.addedToWm = true;
                    if (view.hasFocus() && !focused) {
                        view.clearFocus();
                    }
                } else {
                    wm.updateViewLayout(item.holder, lp);
                }
            } catch (Throwable ignored) {
                item.addedToWm = false;
            }
        }

        // 2. Text sovereignty belongs to native EditText: only sync on token change.
        if (textToken != item.lastToken) {
            setInternalText(view, text);
            item.lastToken = textToken;
        }

        // 3. Configuration updates (only on change).
        if (!TextUtils.equals(view.getHint(), hint)) {
            view.setHint(hint);
        }
        if (!TextUtils.equals(view.getContentDescription(), contentDesc)) {
            view.setContentDescription(contentDesc);
        }
        if (item.appliedInputType != inputType) {
            int ss = view.getSelectionStart();
            int se = view.getSelectionEnd();
            view.setInputType(inputType);
            view.restoreSelection(ss, se);
            item.appliedInputType = inputType;
        }
        // imeOptions must be applied after setInputType (which rewrites default ime action flags).
        if (item.appliedImeOptions != imeOptions) {
            int ss = view.getSelectionStart();
            int se = view.getSelectionEnd();
            view.setImeOptions(imeOptions);
            view.restoreSelection(ss, se);
            item.appliedImeOptions = imeOptions;
        }
        if (autofillHint != null && !autofillHint.isEmpty()) {
            String[] current = view.getAutofillHints();
            if (current == null || current.length != 1 || !autofillHint.equals(current[0])
                    || view.getImportantForAutofill() != View.IMPORTANT_FOR_AUTOFILL_AUTO) {
                view.setAutofillHints(new String[]{autofillHint});
                view.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_AUTO);
            }
        } else if (view.getImportantForAutofill() != View.IMPORTANT_FOR_AUTOFILL_NO
                || (view.getAutofillHints() != null && view.getAutofillHints().length > 0)) {
            view.setAutofillHints(new String[0]);
            view.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        }

        // 4. Password visual runs after setInputType so inputType's default transformation
        //    never overrides the explicit reveal/mask transformation.
        if (!item.visualInitialized || item.passwordMode != passwordMode
                || item.showPassword != showPassword) {
            view.setPasswordVisual(passwordMode, showPassword);
            item.passwordMode = passwordMode;
            item.showPassword = showPassword;
            item.visualInitialized = true;
        }

        // 5. Appearance.
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, textSizeSp);
        view.setTextColor(textColor);
        view.setHintTextColor(hintColor);
        int padH = Math.round(12f * density);
        int padV = Math.round(6f * density);
        if (view.getPaddingLeft() != padH || view.getPaddingRight() != padH
                || view.getPaddingTop() != padV || view.getPaddingBottom() != padV) {
            view.setPadding(padH, padV, padH, padV);
        }
        if (view.getGravity() != (Gravity.CENTER_VERTICAL | Gravity.START)) {
            view.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        }

        // 6. Enabled and focus sync (never shows keyboard implicitly).
        if (view.isEnabled() != enabled) {
            view.setEnabled(enabled);
        }
        // Window focusability and keyboard visibility are owned by explicit user
        // gestures and BridgeOp calls (activateKeyboardWindowUi /
        // releaseAllKeyboardWindowsUi), never toggled per-frame from Rust's
        // `focused` mirror, which avoids focus ping-pong across windows.
    }

    private static boolean isUiThreadNow() {
        return android.os.Looper.myLooper() == android.os.Looper.getMainLooper();
    }

    private void applyWindowFocusableUi(final Item item, final boolean focusableWindow) {
        if (item == null) {
            return;
        }
        int base = android.view.WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | android.view.WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED;
        int flags = focusableWindow
                ? base
                : (base | android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE);
        item.focusableWindow = focusableWindow;
        if (item.lp.flags != flags) {
            item.lp.flags = flags;
            if (item.addedToWm && windowManager != null) {
                try {
                    windowManager.updateViewLayout(item.holder, item.lp);
                } catch (Throwable ignored) {
                }
            }
        }
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            BackHook33.sync(this, item, focusableWindow);
        }
    }

    private void showSoftInputSafe(final OverlayEditText view) {
        if (imm == null || view == null) {
            return;
        }
        try {
            imm.showSoftInput(view, InputMethodManager.SHOW_IMPLICIT);
        } catch (Throwable ignored) {
        }
    }

    private void activateKeyboardWindowUi(final Item target) {
        if (target == null || activity == null || !items.containsValue(target)) {
            return;
        }
        lastFocusGrantMs = android.os.SystemClock.uptimeMillis();
        for (Item other : items.values()) {
            if (other != target && (other.focusableWindow || other.allowFocus)) {
                other.allowFocus = false;
                other.focusGen++;
                if (other.view.hasFocus()) {
                    other.view.clearFocus();
                }
                applyWindowFocusableUi(other, false);
            }
        }
        target.allowFocus = true;
        target.focusGen++;
        final long gen = target.focusGen;
        applyWindowFocusableUi(target, true);
        target.view.requestFocus();
        showSoftInputSafe(target.view);
        // Clearing FLAG_NOT_FOCUSABLE via updateViewLayout moves mCurrentFocus to
        // this panel within ~20ms; do NOT remove/re-add the holder (that tears
        // down the live InputConnection and delays keyboard show by seconds).
        // Retry showSoftInput on fixed offsets until InsetsBridge reports IME
        // visible; calling showSoftInput on an already-visible IME is a no-op.
        scheduleFocusVerify(target, gen, 50L);
        scheduleFocusVerify(target, gen, 150L);
        scheduleFocusVerify(target, gen, 300L);
        scheduleFocusVerify(target, gen, 550L);
    }

    private boolean imeVisibleNow() {
        try {
            float[] snap = InsetsBridge.snapshot();
            return snap != null && snap.length >= 23 && snap[22] > 0.5f;
        } catch (Throwable ignored) {
            return false;
        }
    }

    private void scheduleFocusVerify(final Item target, final long gen, final long delayMs) {
        if (target.holder == null) {
            return;
        }
        target.holder.postDelayed(new Runnable() {
            @Override
            public void run() {
                verifyFocusUi(target, gen);
            }
        }, delayMs);
    }

    private void verifyFocusUi(Item target, long gen) {
        if (activity == null || target == null || items.get(target.fieldId) != target) {
            return;
        }
        if (!target.focusableWindow || !target.allowFocus || gen != target.focusGen) {
            return;
        }
        if (!target.view.hasFocus()) {
            target.view.requestFocus();
        }
        if (!imeVisibleNow()) {
            showSoftInputSafe(target.view);
        }
    }

    private void releaseAllKeyboardWindowsUi(boolean hideIme) {
        lastFocusGrantMs = android.os.SystemClock.uptimeMillis();
        for (Item item : items.values()) {
            item.focusGen++;
            item.allowFocus = false;
        }
        if (hideIme && imm != null) {
            for (Item item : items.values()) {
                try {
                    android.os.IBinder token = item.view.getWindowToken();
                    if (token != null) {
                        imm.hideSoftInputFromWindow(token, 0);
                    }
                } catch (Throwable ignored) {
                }
            }
        }
        for (Item item : items.values()) {
            if (item.view.hasFocus()) {
                item.view.clearFocus();
            }
            item.reportedFocus = false;
            applyWindowFocusableUi(item, false);
        }
        prevImeVisible = false;
    }

    private void hideKeyboardForField(String fieldId) {
        if (!isUiThreadNow() && activity != null) {
            postUi(new Runnable() {
                @Override
                public void run() {
                    releaseAllKeyboardWindowsUi(true);
                }
            });
        } else {
            releaseAllKeyboardWindowsUi(true);
        }
    }

    static class HolderLayout extends FrameLayout {
        final FieldOverlay owner;
        final String fieldId;

        HolderLayout(Context context, FieldOverlay owner, String fieldId) {
            super(context);
            this.owner = owner;
            this.fieldId = fieldId;
        }

        @Override
        public boolean dispatchKeyEvent(KeyEvent event) {
            if (event != null && event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
                // When no OnBackInvoked callback is registered on this panel's
                // dispatcher, Android falls back to dispatching KEYCODE_BACK.
                if (owner.viewServingKeyboard(fieldId)) {
                    if (event.getAction() == KeyEvent.ACTION_UP) {
                        owner.hideKeyboardForField(fieldId);
                    }
                    return true;
                }
            }
            return super.dispatchKeyEvent(event);
        }
    }

    private boolean viewServingKeyboard(String fieldId) {
        Item it = items.get(fieldId);
        return it != null && (it.focusableWindow || it.view.hasFocus());
    }

    /** API 33+ per-panel Back hook using public View.findOnBackInvokedDispatcher(). */
    private static final class BackHook33 {
        static void sync(FieldOverlay owner, Item item, boolean want) {
            try {
                HolderBack33 cb = item.backCallback instanceof HolderBack33
                        ? (HolderBack33) item.backCallback : null;
                android.window.OnBackInvokedDispatcher d = item.holder.findOnBackInvokedDispatcher();
                if (d == null) {
                    return;
                }
                if (want) {
                    if (cb == null) {
                        cb = new HolderBack33(owner, item.fieldId);
                        item.backCallback = cb;
                    }
                    if (!cb.registered) {
                        d.registerOnBackInvokedCallback(
                                android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, cb);
                        cb.registered = true;
                    }
                } else if (cb != null && cb.registered) {
                    d.unregisterOnBackInvokedCallback(cb);
                    cb.registered = false;
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private static final class HolderBack33 implements android.window.OnBackInvokedCallback {
        final FieldOverlay owner;
        final String fieldId;
        boolean registered;

        HolderBack33(FieldOverlay owner, String fieldId) {
            this.owner = owner;
            this.fieldId = fieldId;
        }

        @Override
        public void onBackInvoked() {
            owner.hideKeyboardForField(fieldId);
        }
    }

    private void attachCallbacks(final OverlayEditText view, final String id) {
        view.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {
            }

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {
            }

            @Override
            public void afterTextChanged(Editable s) {
                String cur = s != null ? s.toString() : "";
                textMirror.put(id, cur);
                selStartMirror.put(id, view.getSelectionStart());
                if (!view.internalSet) {
                    postEvent("change\t" + id);
                }
            }
        });
        view.setOnFocusChangeListener(new View.OnFocusChangeListener() {
            @Override
            public void onFocusChange(View v, boolean hasFocus) {
                Item item = items.get(id);
                if (item == null || item.suppressFocus) {
                    return;
                }
                if (hasFocus) {
                    if (!item.reportedFocus) {
                        item.reportedFocus = true;
                        postEvent("focus\t" + id);
                    }
                } else if (item.allowFocus) {
                    // Transient blur inside an active editing session (window
                    // focus transfer or holder rebind) is not user dismissal.
                    return;
                } else if (item.reportedFocus) {
                    item.reportedFocus = false;
                    postEvent("blur\t" + id);
                }
            }
        });
        view.setOnTouchListener(new View.OnTouchListener() {
            @Override
            public boolean onTouch(View v, MotionEvent event) {
                if (event != null && event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    Item it = items.get(id);
                    if (it != null) {
                        it.allowFocus = true;
                        activateKeyboardWindowUi(it);
                    }
                } else if (event != null && event.getActionMasked() == MotionEvent.ACTION_UP) {
                    final Item it = items.get(id);
                    if (it != null && it.allowFocus) {
                        view.postDelayed(new Runnable() {
                            @Override
                            public void run() {
                                if (it.allowFocus && !imeVisibleNow()) {
                                    showSoftInputSafe(it.view);
                                }
                            }
                        }, 30L);
                    }
                }
                return false; // keep native cursor placement, handles and magnifier working
            }
        });
        view.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView v, int actionId, KeyEvent event) {
                if (!(v instanceof OverlayEditText)) {
                    return false;
                }
                OverlayEditText et = (OverlayEditText) v;
                if (isComposingText(v)) {
                    if (et.activeBase != null) {
                        et.activeBase.finishComposingText();
                    }
                    return true;
                }
                if (event != null && actionId == 0) {
                    int mask = et.getImeOptions() & EditorInfo.IME_MASK_ACTION;
                    return et.runImeAction(mask != 0 ? mask : EditorInfo.IME_ACTION_DONE);
                }
                return et.runImeAction(actionId);
            }
        });
    }

    private static boolean isComposingText(TextView view) {
        CharSequence t = view != null ? view.getText() : null;
        if (t instanceof android.text.Spannable) {
            android.text.Spannable sp = (android.text.Spannable) t;
            int cs = android.view.inputmethod.BaseInputConnection.getComposingSpanStart(sp);
            int ce = android.view.inputmethod.BaseInputConnection.getComposingSpanEnd(sp);
            return cs >= 0 && ce > cs;
        }
        return false;
    }

    private void setInternalText(OverlayEditText view, String text) {
        view.internalSet = true;
        try {
            view.setText(text == null ? "" : text);
            CharSequence cur = view.getText();
            int end = cur != null ? cur.length() : 0;
            view.setSelection(end);
            textMirror.put(view.fieldId, cur != null ? cur.toString() : "");
            selStartMirror.put(view.fieldId, view.getSelectionStart());
        } finally {
            view.internalSet = false;
        }
    }

    public void endFrame() {
        postUi(new Runnable() {
            @Override
            public void run() {
                endFrameUi();
            }
        });
    }

    private void endFrameUi() {
        if (activity == null) {
            return;
        }
        boolean removedFocused = false;
        Iterator<Map.Entry<String, Item>> it = items.entrySet().iterator();
        while (it.hasNext()) {
            Map.Entry<String, Item> entry = it.next();
            if (!frameIds.contains(entry.getKey())) {
                Item removed = entry.getValue();
                OverlayEditText v = removed.view;
                if (v.hasFocus()) {
                    removedFocused = true;
                }
                removeHolder(removed);
                it.remove();
            }
        }
        if (removedFocused) {
            releaseAllKeyboardWindowsUi(true);
            return;
        }
        boolean imeNowVisible = false;
        try {
            float[] snap = InsetsBridge.snapshot();
            if (snap != null && snap.length >= 24) {
                imeNowVisible = snap[22] > 0.5f || (snap[23] > 0.5f && snap[19] > 1f);
            }
        } catch (Throwable ignored) {
        }
        long nowMs = android.os.SystemClock.uptimeMillis();
        if (prevImeVisible && !imeNowVisible && nowMs - lastFocusGrantMs > 350L) {
            // Keyboard closed outside FieldOverlay (IME's own Back handling, IME
            // hide button, etc.). Clear EditText focus so blur reaches Rust
            // (focused_key=None) and return mCurrentFocus to YonderActivity.
            releaseAllKeyboardWindowsUi(false);
            return;
        }
        prevImeVisible = imeNowVisible;
    }

    public void requestFocusAndKeyboard(final String id) {
        postUi(new Runnable() {
            @Override
            public void run() {
                requestFocusAndKeyboardUi(id);
            }
        });
    }

    private void requestFocusAndKeyboardUi(String id) {
        if (activity == null || id == null) {
            return;
        }
        Item item = items.get(id);
        if (item != null) {
            item.allowFocus = true;
            activateKeyboardWindowUi(item);
        }
    }

    public void hideKeyboard() {
        postUi(new Runnable() {
            @Override
            public void run() {
                hideKeyboardUi();
            }
        });
    }

    private void removeHolder(Item item) {
        if (item != null) {
            item.focusGen++;
            item.allowFocus = false;
            item.suppressFocus = true;
        }
        applyWindowFocusableUi(item, false);
        if (item != null) {
            item.suppressFocus = false;
            item.reportedFocus = false;
        }
        if (item != null && item.addedToWm && windowManager != null) {
            try {
                windowManager.removeViewImmediate(item.holder);
            } catch (Throwable ignored) {
            }
        }
        if (item != null) {
            item.addedToWm = false;
        }
    }

    private void hideKeyboardUi() {
        if (activity == null) {
            return;
        }
        releaseAllKeyboardWindowsUi(true);
    }

    /** Non-blocking mirror read: safe from android_main without touching UI thread. */
    public String getText(final String id) {
        if (activity == null || id == null) {
            return "";
        }
        String v = textMirror.get(id);
        return v != null ? v : "";
    }

    /** Non-blocking mirror read: safe from android_main without touching UI thread. */
    public int getSelectionStart(final String id) {
        if (activity == null || id == null) {
            return -1;
        }
        Integer v = selStartMirror.get(id);
        return v != null ? v.intValue() : -1;
    }

    public void setTextWithToken(final String id, final String text, final long textToken) {
        postUi(new Runnable() {
            @Override
            public void run() {
                if (activity == null || id == null) {
                    return;
                }
                Item item = items.get(id);
                if (item != null) {
                    setInternalText(item.view, text);
                    item.lastToken = textToken;
                }
            }
        });
    }

    public void setSelection(final String id, final int start, final int end) {
        postUi(new Runnable() {
            @Override
            public void run() {
                setSelectionUi(id, start, end);
            }
        });
    }

    private void setSelectionUi(String id, int start, int end) {
        if (activity == null || id == null) {
            return;
        }
        Item item = items.get(id);
        if (item != null) {
            int len = item.view.getText() != null ? item.view.getText().length() : 0;
            int s = Math.max(0, Math.min(start, len));
            int e = Math.max(0, Math.min(end, len));
            if (e < s) {
                e = s;
            }
            item.view.setSelection(s, e);
            selStartMirror.put(id, item.view.getSelectionStart());
        }
    }

    public String[] pollEvents() {
        if (activity == null) {
            return new String[0];
        }
        ArrayList<String> out = new ArrayList<>();
        String line;
        while ((line = events.poll()) != null) {
            out.add(line);
        }
        return out.toArray(new String[0]);
    }

    public void commitAutofill() {
        postUi(new Runnable() {
            @Override
            public void run() {
                if (activity == null) {
                    return;
                }
                AutofillManager am = activity.getSystemService(AutofillManager.class);
                if (am != null && am.isEnabled()) {
                    try {
                        am.commit();
                    } catch (IllegalStateException ignored) {
                    }
                }
            }
        });
    }

    public void cancelAutofill() {
        postUi(new Runnable() {
            @Override
            public void run() {
                if (activity == null) {
                    return;
                }
                AutofillManager am = activity.getSystemService(AutofillManager.class);
                if (am != null) {
                    try {
                        am.cancel();
                    } catch (IllegalStateException ignored) {
                    }
                }
            }
        });
    }

    public void destroy() {
        textMirror.clear();
        selStartMirror.clear();
        postUi(new Runnable() {
            @Override
            public void run() {
                destroyUi();
            }
        });
    }

    private void destroyUi() {
        try {
            hideKeyboardUi();
            for (Item item : items.values()) {
                removeHolder(item);
            }
        } catch (Throwable ignored) {
        } finally {
            items.clear();
            frameIds.clear();
            events.clear();
            textMirror.clear();
            selStartMirror.clear();
            windowManager = null;
            content = null;
            activity = null;
        }
    }
}
