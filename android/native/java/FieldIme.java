package cool.cnb.yonder;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Color;
import android.graphics.Rect;
import android.os.Build;
import android.util.Base64;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.text.Editable;
import android.text.TextWatcher;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Soft-keyboard bridge for local egui text fields.
 *
 * <p>A small transparent EditText lives inside the main Activity window (never
 * inside a separate Dialog) so Android targets the Activity window for IME
 * resize/occlusion, and long-press paste never triggers a secure keyboard.
 * inputType is plain TYPE_CLASS_TEXT on purpose: password variations make
 * several Chinese ROMs hijack the session into their own secure keyboard,
 * which blocks third-party IMEs and clipboard paste. egui already masks
 * password characters on screen.
 *
 * <p>The EditText holds only the active composing draft. Committed text is
 * forwarded to Rust as messages and the draft is cleared so the next
 * composition starts clean. Messages are newline-delimited lines whose text
 * payload is Base64, so no payload can contain a newline or delimiter:
 * <pre>
 * closed</pre>
 * pre:<base64>:<activeStartChars>:<activeEndChars> (activeEnd -1 for none)</pre>
 * text:<base64> / paste:<base64> / del:<before>:<after> / enter / key:<name>
 */
public final class FieldIme {
    private final Activity activity;
    private final FrameLayout root;
    private final Box field;
    private final InputMethodManager imm;
    private final ConcurrentLinkedQueue<String> messages = new ConcurrentLinkedQueue<>();
    private final Object syncLock = new Object();
    private volatile int occlusionBottomPx;
    private volatile boolean imeVisible;
    private volatile float lastX = Float.NaN;
    private volatile float lastY = Float.NaN;
    private boolean inSync;
    private String lastPre = "";

    public FieldIme(Activity activity) {
        this.activity = activity;
        this.root = activity.findViewById(android.R.id.content);
        this.imm = (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE);
        this.field = new Box(activity, this);
        activity.runOnUiThread(this::attach);
    }

    private void attach() {
        if (field.getParent() == null) {
            FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(2, 2);
            lp.gravity = Gravity.TOP | Gravity.START;
            root.addView(field, lp);
        }
        // Keep the main Activity window itself in resize mode when the IME shows.
        Window window = activity.getWindow();
        if (window != null) {
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                    | WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN);
        }
        root.getViewTreeObserver().addOnGlobalLayoutListener(new ViewTreeObserver.OnGlobalLayoutListener() {
            @Override public void onGlobalLayout() {
                updateOcclusion();
            }
        });
        updateOcclusion();
    }

    private void updateOcclusion() {
        try {
            if (root == null || root.getHeight() <= 0) return;
            Rect visible = new Rect();
            root.getWindowVisibleDisplayFrame(visible);
            int[] loc = new int[2];
            root.getLocationOnScreen(loc);
            int windowBottom = loc[1] + root.getHeight();
            int occ = Math.max(0, windowBottom - visible.bottom);
            boolean visibleIme = occ > 0;
            if (Build.VERSION.SDK_INT >= 30) {
                WindowInsets insets = root.getRootWindowInsets();
                if (insets != null) {
                    int imeBottom = insets.getInsets(WindowInsets.Type.ime()).bottom;
                    // Use max (never sum) so a window already resized above the IME
                    // (where frame occlusion is 0 and ime inset is 0) never double counts.
                    occ = Math.max(occ, imeBottom);
                    visibleIme = insets.isVisible(WindowInsets.Type.ime());
                }
            }
            occlusionBottomPx = occ;
            imeVisible = visibleIme;
        } catch (Throwable ignored) {
        }
    }

    /** Drain pending messages. Safe to call from any thread. */
    public String poll() {
        List<String> batch = new ArrayList<>();
        String line;
        while ((line = messages.poll()) != null) batch.add(line);
        if (batch.isEmpty()) return "";
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < batch.size(); i++) {
            if (i > 0) sb.append('\n');
            sb.append(batch.get(i));
        }
        return sb.toString();
    }

    /** Physical pixels of the window bottom covered by the soft keyboard (0 if none). */
    public int occlusionBottomPx() {
        return occlusionBottomPx;
    }

    /** Whether the soft keyboard is currently shown (WindowInsets.Type.ime on API 30+). */
    public boolean imeVisible() {
        return imeVisible;
    }

    /** Position the IME anchor at window-relative physical pixels (cx, cy) and show keyboard. */
    public void focus(float cxPx, float cyPx, boolean newSession) {
        activity.runOnUiThread(() -> {
            if (root.getWidth() <= 0 && root.getHeight() <= 0) return;
            int[] loc = new int[2];
            root.getLocationInWindow(loc);
            int localX = Math.round(cxPx - loc[0]);
            int localY = Math.round(cyPx - loc[1]);
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) field.getLayoutParams();
            if (lp != null && (lastX != localX || lastY != localY || newSession)) {
                lp.leftMargin = localX;
                lp.topMargin = localY;
                field.setLayoutParams(lp);
                lastX = localX;
                lastY = localY;
            }
            if (newSession) {
                messages.clear();
                synchronized (syncLock) {
                    inSync = true;
                    try { field.getText().clear(); } finally { inSync = false; }
                    lastPre = "";
                }
                field.requestFocus();
                imm.restartInput(field);
                field.post(() -> {
                    if (field.hasFocus() && field.isAttachedToWindow()) {
                        imm.showSoftInput(field, 0);
                    }
                });
            } else if (!field.hasFocus()) {
                field.requestFocus();
                imm.showSoftInput(field, 0);
            }
            updateOcclusion();
        });
    }

    /** Dismiss the soft keyboard and detach focus from the bridge view. */
    public void blur() {
        imeVisible = false;
        activity.runOnUiThread(() -> {
            if (imm != null) imm.hideSoftInputFromWindow(field.getWindowToken(), 0);
            field.clearFocus();
            synchronized (syncLock) {
                inSync = true;
                try { field.getText().clear(); } finally { inSync = false; }
                lastPre = "";
            }
            messages.clear();
            occlusionBottomPx = 0;
            imeVisible = false;
        });
    }

    /** Read plain text from the system clipboard (empty string when none). */
    public String clipboardText() {
        try {
            ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm == null || !cm.hasPrimaryClip()) return "";
            ClipData clip = cm.getPrimaryClip();
            if (clip == null || clip.getItemCount() == 0) return "";
            CharSequence text = clip.getItemAt(0).coerceToText(activity);
            return text == null ? "" : text.toString();
        } catch (Throwable ignored) {
            return "";
        }
    }

    /** Remove the helper view when the Rust owner is dropped. */
    public void close() {
        blur();
        activity.runOnUiThread(() -> {
            if (field.getParent() != null) ((ViewGroup) field.getParent()).removeView(field);
        });
    }

    private static String b64(String s) {
        return Base64.encodeToString(s.getBytes(StandardCharsets.UTF_8), Base64.NO_WRAP);
    }

    private void onDraftChanged() {
        synchronized (syncLock) {
            if (inSync) return;
            Editable s = field.getText();
            int cs = BaseInputConnection.getComposingSpanStart(s);
            int ce = BaseInputConnection.getComposingSpanEnd(s);
            inSync = true;
            try {
                if (cs >= 0 && ce >= cs && ce <= s.length()) {
                    String pre = s.subSequence(cs, ce).toString();
                    int[] range = preeditActiveRange(s, cs, ce);
                    if (!pre.equals(lastPre)) {
                        messages.add("pre:" + b64(pre) + ":" + range[0] + ":" + range[1]);
                        lastPre = pre;
                    }
                    return;
                }
                // No composing span: everything in the draft is committed text.
                String committed = s.toString();
                s.clear();
                if (!committed.isEmpty()) {
                    messages.add("text:" + b64(committed));
                } else if (!lastPre.isEmpty()) {
                    messages.add("pre_clear");
                }
                lastPre = "";
            } finally {
                inSync = false;
            }
        }
    }

    private int[] preeditActiveRange(Editable s, int cs, int ce) {
        int selStart = field.getSelectionStart();
        int selEnd = field.getSelectionEnd();
        if (selStart < cs || selEnd > ce || selStart > selEnd) return new int[]{-1, -1};
        String beforeStart = s.subSequence(cs, selStart).toString();
        String inSel = s.subSequence(selStart, selEnd).toString();
        int a = beforeStart.codePointCount(0, beforeStart.length());
        int b = a + inSel.codePointCount(0, inSel.length());
        return new int[]{a, b};
    }

    private void afterSuperPreeditChange() {
        onDraftChanged();
    }

    private final class ImeConnection extends InputConnectionWrapper {
        ImeConnection(InputConnection target) { super(target, true); }

        @Override public boolean deleteSurroundingText(int before, int after) {
            if (field.getText().length() == 0) {
                if (before > 0 || after > 0) messages.add("del:" + before + ":" + after);
                return true;
            }
            boolean ok = super.deleteSurroundingText(before, after);
            afterSuperPreeditChange();
            return ok;
        }

        @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            if (field.getText().length() == 0) {
                if (before > 0 || after > 0) messages.add("del:" + before + ":" + after);
                return true;
            }
            boolean ok = super.deleteSurroundingTextInCodePoints(before, after);
            afterSuperPreeditChange();
            return ok;
        }

        @Override public boolean finishComposingText() {
            boolean ok = super.finishComposingText();
            afterSuperPreeditChange();
            return ok;
        }

        @Override public boolean commitText(CharSequence text, int newCursorPosition) {
            boolean ok = super.commitText(text, newCursorPosition);
            // commitText("" ) removes composing spans without necessarily changing text;
            // ensure the completion state is always published.
            afterSuperPreeditChange();
            return ok;
        }

        @Override public boolean performEditorAction(int action) {
            if (action != EditorInfo.IME_ACTION_NONE) {
                messages.add("enter");
                return true;
            }
            return super.performEditorAction(action);
        }

        @Override public boolean sendKeyEvent(KeyEvent event) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                int code = event.getKeyCode();
                boolean ctrl = (event.getMetaState() & KeyEvent.META_CTRL_ON) != 0;
                if (ctrl && code == KeyEvent.KEYCODE_V) {
                    String clip = clipboardText();
                    if (!clip.isEmpty()) messages.add("paste:" + b64(clip));
                    return true;
                }
                if (code == KeyEvent.KEYCODE_DEL && field.getText().length() == 0) {
                    messages.add("del:1:0");
                    return true;
                }
                if (code == KeyEvent.KEYCODE_FORWARD_DEL && field.getText().length() == 0) {
                    messages.add("del:0:1");
                    return true;
                }
                if (code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_NUMPAD_ENTER) {
                    messages.add("enter");
                    return true;
                }
                String named = namedKey(code);
                if (named != null) {
                    messages.add("key:" + named);
                    return true;
                }
            }
            return super.sendKeyEvent(event);
        }

        private String namedKey(int code) {
            switch (code) {
                case KeyEvent.KEYCODE_DPAD_LEFT: return "ArrowLeft";
                case KeyEvent.KEYCODE_DPAD_RIGHT: return "ArrowRight";
                case KeyEvent.KEYCODE_DPAD_UP: return "ArrowUp";
                case KeyEvent.KEYCODE_DPAD_DOWN: return "ArrowDown";
                case KeyEvent.KEYCODE_HOME: return "Home";
                case KeyEvent.KEYCODE_MOVE_END: return "End";
                default: return null;
            }
        }
    }

    private static final class Box extends EditText {
        private final FieldIme owner;
        Box(Activity activity, FieldIme owner) {
            super(activity);
            this.owner = owner;
            setBackgroundColor(Color.TRANSPARENT);
            setTextColor(Color.TRANSPARENT);
            setCursorVisible(false);
            setAlpha(0f);
            setSingleLine(true);
            setTextSize(16f);
            setPadding(0, 0, 0, 0);
            setGravity(Gravity.TOP | Gravity.START);
            setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
            setInputType(android.text.InputType.TYPE_CLASS_TEXT);
            setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_ACTION_DONE);
            addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
                @Override public void afterTextChanged(Editable s) { owner.onDraftChanged(); }
            });
        }

        @Override public InputConnection onCreateInputConnection(EditorInfo out) {
            InputConnection base = super.onCreateInputConnection(out);
            if (base == null) return null;
            // Plain text only: never VISIBLE_PASSWORD/PASSWORD (avoids OEM secure keyboards).
            out.inputType = android.text.InputType.TYPE_CLASS_TEXT;
            out.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_ACTION_DONE;
            return owner.new ImeConnection(base);
        }

        @Override public boolean onTouchEvent(MotionEvent event) {
            // Let egui's own TextEdit handle taps, cursor placement and selection gestures.
            return false;
        }

        @Override public boolean onKeyDown(int keyCode, KeyEvent event) {
            if (event.isCtrlPressed() && keyCode == KeyEvent.KEYCODE_V) {
                String clip = owner.clipboardText();
                if (!clip.isEmpty()) owner.messages.add("paste:" + b64(clip));
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_ENTER || keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) owner.messages.add("enter");
                return true;
            }
            if (owner.field.getText().length() == 0) {
                if (keyCode == KeyEvent.KEYCODE_DEL) {
                    owner.messages.add("del:1:0");
                    return true;
                }
                if (keyCode == KeyEvent.KEYCODE_FORWARD_DEL) {
                    owner.messages.add("del:0:1");
                    return true;
                }
            }
            return super.onKeyDown(keyCode, event);
        }

        @Override public boolean onKeyPreIme(int keyCode, KeyEvent event) {
            if (keyCode == KeyEvent.KEYCODE_BACK && event.getAction() == KeyEvent.ACTION_UP) {
                // Distinct from focus-loss "closed": Back that also reaches the
                // native key queue must not pop a second navigation layer.
                owner.messages.add("back_closed");
            }
            return false;
        }

        @Override protected void onFocusChanged(boolean gainFocus, int direction, Rect previouslyFocusedRect) {
            super.onFocusChanged(gainFocus, direction, previouslyFocusedRect);
            if (!gainFocus) owner.messages.add("closed");
        }
    }
}
