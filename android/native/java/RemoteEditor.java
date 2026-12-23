package cool.cnb.yonder;

import android.app.Activity;
import android.app.Dialog;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.text.Editable;
import android.text.InputFilter;
import android.text.InputType;
import android.text.Selection;
import android.text.TextWatcher;
import android.text.method.PasswordTransformationMethod;
import android.view.Gravity;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowManager.LayoutParams;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.lang.ref.WeakReference;
import java.util.Arrays;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * The phone's keyboard, in one of the two styles the controller offers.
 *
 * <p>Segment collects a draft in a local EditText; only the Send button or the
 * keyboard SEND action submits it (never local editing, never local Backspace).
 * Segment password mode masks locally with textPassword and sends the original
 * text. Any pure printable ASCII draft is typed on the remote as HID keys by
 * Rust, without a 32-character cut-off or clipboard permission.
 *
 * <p>Direct keeps a real Editable mirror on its EditText and emits diffs of
 * committed text (excluding composing spans) plus explicit codepoint-aligned
 * deletes. Java -> Rust lines (one per poll() entry, "" means dismissed):
 *   text:&lt;text&gt;            committed direct text
 *   send:&lt;seq&gt;:&lt;text&gt;      explicit Segment submission
 *   key:bs | key:fdel | key:enter | key:kpenter | key:esc
 *   pkey:&lt;androidKeyCode&gt;:&lt;0|1&gt;:&lt;0|1&gt;  physical key down/up/repeat
 */
public final class RemoteEditor implements Runnable {
    private static final int MAX_UTF16 = 4096;
    private static final int ACCENT_TEXT = 0xff82dcd5;
    private static final int WARN_TEXT = 0xffffc857;
    private static final int MUTED_TEXT = 0xffb9c4d4;
    private static final int ERROR_TEXT = 0xffff8a80;

    private static String savedSegmentDraft = "";
    private static boolean segmentPasswordMode = false;
    private static volatile WeakReference<RemoteEditor> openInstance;

    /** Truncate to at most {@code maxUnits} UTF-16 code units on codepoint boundary. */
    private static int utf16PrefixEnd(CharSequence s, int start, int end, int maxUnits) {
        int i = start;
        int used = 0;
        while (i < end) {
            int cp = cpAt(s, i, end);
            int cc = Character.charCount(cp);
            if (used + cc > maxUnits) break;
            used += cc;
            i += cc;
        }
        return i;
    }

    /** Codepoint at i without reading past {@code limit}. */
    private static int cpAt(CharSequence s, int i, int limit) {
        char c = s.charAt(i);
        if (Character.isHighSurrogate(c) && i + 1 < limit) {
            char next = s.charAt(i + 1);
            if (Character.isLowSurrogate(next)) return Character.toCodePoint(c, next);
        }
        return c;
    }

    /** Start index of the whole codepoint ending at UTF-16 index {@code i}. */
    private static int prevCpStart(CharSequence s, int i) {
        if (i >= 2) {
            char low = s.charAt(i - 1);
            char high = s.charAt(i - 2);
            if (Character.isHighSurrogate(high) && Character.isLowSurrogate(low)) return i - 2;
        }
        return Math.max(0, i - 1);
    }

    private static int[] cpsOf(CharSequence s) {
        int[] tmp = new int[s.length()];
        int n = 0;
        for (int i = 0; i < s.length();) {
            int cp = cpAt(s, i, s.length());
            tmp[n++] = cp;
            i += Character.charCount(cp);
        }
        return Arrays.copyOf(tmp, n);
    }

    private static int cpCountBefore(CharSequence s, int utf16Index) {
        int n = 0;
        int i = 0;
        int limit = Math.min(utf16Index, s.length());
        while (i < limit) {
            i += Character.charCount(cpAt(s, i, limit));
            n++;
        }
        return n;
    }

    private static boolean hasControl(CharSequence s) {
        for (int i = 0; i < s.length(); i++) {
            if (Character.isISOControl(s.charAt(i))) return true;
        }
        return false;
    }

    private static boolean isSystemKey(int code) {
        return code == KeyEvent.KEYCODE_BACK || code == KeyEvent.KEYCODE_HOME
                || code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN
                || code == KeyEvent.KEYCODE_VOLUME_MUTE || code == KeyEvent.KEYCODE_POWER
                || code == KeyEvent.KEYCODE_APP_SWITCH;
    }

    private static boolean isEditKey(int code) {
        return code == KeyEvent.KEYCODE_DEL || code == KeyEvent.KEYCODE_FORWARD_DEL
                || code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_NUMPAD_ENTER
                || code == KeyEvent.KEYCODE_ESCAPE;
    }

    /** Codepoint-safe UTF-16 limit filter: never splits a surrogate pair. */
    private static final InputFilter UTF16_LIMIT = new InputFilter() {
        @Override public CharSequence filter(CharSequence source, int start, int end,
                                             android.text.Spanned dest, int dstart, int dend) {
            int existing = dest.length() - Math.max(0, dend - dstart);
            int budget = MAX_UTF16 - Math.max(0, existing);
            if (budget <= 0) return "";
            int last = utf16PrefixEnd(source, start, end, budget);
            return last == end ? null : source.subSequence(start, last);
        }
    };

    private interface EditOp {
        boolean run();
    }

    private static final class Committed {
        int[] cps;
        int caretCp;
    }

    private final Activity activity;
    private final boolean clipboard;
    private final boolean direct;
    private final ConcurrentLinkedQueue<String> messages = new ConcurrentLinkedQueue<>();
    private final AtomicBoolean notifiedClosed = new AtomicBoolean(false);
    private volatile boolean closingFromRust = false;
    private volatile String statusFromRust = "";

    private Dialog dialog;
    private EditText field;
    private Button sendButton;
    private Button passwordButton;
    private Button eyeButton;
    private Button closeButton;
    private Button remoteBackspaceButton;
    private Button remoteEnterButton;
    private Button remoteEscButton;
    private Button clearButton;
    private TextView remoteLabelView;
    private TextView noteView;

    private boolean passwordMode;
    private boolean revealed = false;
    private long sendSeq = 1;
    private int localErrorKind = 0;

    public RemoteEditor(Activity activity, boolean clipboard, boolean direct) {
        this.activity = activity;
        this.clipboard = clipboard;
        this.direct = direct;
        activity.runOnUiThread(this);
    }

    // Called from the Rust event loop; an empty string closes this instance.
    public String poll() { return messages.poll(); }

    public void close() {
        closingFromRust = true;
        activity.runOnUiThread(() -> {
            saveDraftOnClose();
            if (dialog != null && dialog.isShowing()) dialog.dismiss();
            clearOpenInstance();
        });
    }

    private void clearOpenInstance() {
        WeakReference<RemoteEditor> ref = openInstance;
        if (ref != null && ref.get() == this) openInstance = null;
    }

    /** Re-apply UiStrings to visible labels/buttons/status without touching draft or selection. */
    public void refreshStrings() {
        if (android.os.Looper.myLooper() != activity.getMainLooper()) {
            activity.runOnUiThread(this::refreshStrings);
            return;
        }
        if (sendButton != null) {
            sendButton.setText(UiStrings.send());
            sendButton.setContentDescription(UiStrings.sendDraftToRemote());
        }
        if (closeButton != null) {
            closeButton.setText(direct ? UiStrings.done() : UiStrings.close());
            closeButton.setContentDescription(
                    direct ? UiStrings.closeKeyboard() : UiStrings.closeKeyboardDraftDesc());
        }
        if (remoteBackspaceButton != null) {
            remoteBackspaceButton.setText(UiStrings.backspace());
            remoteBackspaceButton.setContentDescription(
                    direct ? UiStrings.remoteBackspaceDesc() : UiStrings.remoteBackspaceNoDraftDesc());
        }
        if (remoteEnterButton != null) {
            remoteEnterButton.setText(UiStrings.enter());
            remoteEnterButton.setContentDescription(
                    direct ? UiStrings.remoteEnterDesc() : UiStrings.remoteEnterNoDraftDesc());
        }
        if (remoteEscButton != null) {
            remoteEscButton.setText(UiStrings.esc());
            remoteEscButton.setContentDescription(UiStrings.remoteEscDesc());
        }
        if (clearButton != null) {
            clearButton.setText(UiStrings.clear());
            clearButton.setContentDescription(UiStrings.clearDraftDesc());
        }
        if (remoteLabelView != null) {
            remoteLabelView.setText(UiStrings.remoteKeysLabel());
        }
        if (!direct) updateSegmentButtons();
        refreshNote();
    }

    /** Called from Rust (via JNI) after language tag changes to refresh open keyboard UI. */
    public static void refreshOpenDialogs() {
        WeakReference<RemoteEditor> ref = openInstance;
        RemoteEditor current = ref == null ? null : ref.get();
        if (current != null) current.refreshStrings();
    }

    /** Called from Rust (via JNI) with queue count / failure notice. */
    public void updateStatus(String status) {
        statusFromRust = status == null ? "" : status;
        activity.runOnUiThread(this::refreshNote);
    }

    private int dp(int value) {
        return Math.round(value * activity.getResources().getDisplayMetrics().density);
    }

    private Button button(LinearLayout bar, String title, String description, int color,
                          View.OnClickListener listener) {
        Button b = new Button(activity, null, android.R.attr.borderlessButtonStyle);
        b.setText(title);
        b.setTextSize(13);
        b.setTextColor(color);
        b.setMinWidth(dp(48));
        b.setMinimumHeight(dp(48));
        b.setPadding(dp(10), 0, dp(10), 0);
        if (description != null) b.setContentDescription(description);
        b.setOnClickListener(listener);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, dp(48));
        lp.setMargins(dp(8), 0, 0, 0);
        bar.addView(b, lp);
        return b;
    }

    private void notifyClosed() {
        if (notifiedClosed.compareAndSet(false, true)) messages.add("");
    }

    private void dismissFromUser() {
        if (dialog != null) dialog.dismiss();
        else notifyClosed();
    }

    private void saveDraftOnClose() {
        if (!direct && field != null) {
            // Normal Segment drafts survive close/reopen for retry; password
            // drafts and revealed state never linger across a closed keyboard.
            savedSegmentDraft = passwordMode ? "" : field.getText().toString();
        }
        revealed = false;
    }

    private void showLocalError(int kind) {
        localErrorKind = kind;
        activity.runOnUiThread(this::refreshNote);
    }

    private String localErrorText() {
        switch (localErrorKind) {
            case 1: return UiStrings.composingWaitError();
            case 2: return UiStrings.draftTooLongError();
            case 3: return UiStrings.draftControlCharError();
            default: return "";
        }
    }

    // ------------------------------------------------------------------ Segment

    private void applySegmentInputType() {
        int type = passwordMode
                ? (InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD)
                : InputType.TYPE_CLASS_TEXT;
        if (field.getInputType() != type) {
            // TextView.setInputType restarts input once on a real type change.
            field.setInputType(type);
        }
        field.setImeOptions(EditorInfo.IME_FLAG_NO_FULLSCREEN
                | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING | EditorInfo.IME_ACTION_SEND);
        applyTransformationOnly();
    }

    private void applyTransformationOnly() {
        if (field == null) return;
        int ss = Selection.getSelectionStart(field.getText());
        int se = Selection.getSelectionEnd(field.getText());
        boolean mask = passwordMode && !revealed;
        if (mask) field.setTransformationMethod(PasswordTransformationMethod.getInstance());
        else field.setTransformationMethod(null);
        int len = field.getText().length();
        int s1 = Math.max(0, Math.min(ss < 0 ? len : ss, len));
        int s2 = Math.max(0, Math.min(se < 0 ? len : se, len));
        Selection.setSelection(field.getText(), s1, s2);
    }

    private void updateSegmentButtons() {
        boolean hasDraft = field != null && field.getText().length() > 0;
        if (sendButton != null) {
            sendButton.setEnabled(hasDraft);
            sendButton.setAlpha(hasDraft ? 1f : 0.45f);
        }
        if (passwordButton != null) {
            passwordButton.setText(passwordMode ? UiStrings.passwordModeOn() : UiStrings.passwordModeOff());
            passwordButton.setContentDescription(
                    passwordMode ? UiStrings.disablePasswordMode() : UiStrings.enablePasswordMode());
        }
        if (eyeButton != null) {
            eyeButton.setEnabled(passwordMode);
            eyeButton.setAlpha(passwordMode ? 1f : 0.45f);
            String label = !passwordMode ? UiStrings.eyeIdle()
                    : (revealed ? UiStrings.hide() : UiStrings.show());
            eyeButton.setText(label);
            eyeButton.setContentDescription(!passwordMode ? UiStrings.eyeDisabledDesc()
                    : (revealed ? UiStrings.hidePasswordDesc() : UiStrings.showPasswordDesc()));
        }
    }

    private void refreshNote() {
        if (noteView == null) return;
        String localError = localErrorText();
        StringBuilder sb = new StringBuilder();
        String perm = clipboard ? UiStrings.clipboardReady() : UiStrings.noClipboardPermission();
        boolean error = false;
        if (direct) {
            sb.append(UiStrings.directToRemote()).append(" · ").append(perm);
            if (!localError.isEmpty()) {
                sb.append('\n').append(localError);
                error = true;
            } else if (!statusFromRust.isEmpty()) {
                sb.append('\n').append(statusFromRust);
                error = UiStrings.statusLooksLikeError(statusFromRust);
            } else {
                sb.append('\n').append(UiStrings.directIdleHint());
            }
        } else {
            int len = field != null ? field.getText().length() : 0;
            String mode = passwordMode
                    ? (revealed ? UiStrings.passwordModeVisibleNote() : UiStrings.passwordModeMaskedNote())
                    : UiStrings.segmentModeLabel();
            sb.append(mode).append(" · ").append(perm).append(" · ").append(len).append("/").append(MAX_UTF16);
            if (!localError.isEmpty()) {
                sb.append('\n').append(localError);
                error = true;
            } else if (!statusFromRust.isEmpty()) {
                sb.append('\n').append(statusFromRust);
            } else {
                sb.append('\n').append(UiStrings.segmentIdleHint());
            }
        }
        noteView.setText(sb.toString());
        noteView.setTextColor(error ? ERROR_TEXT : MUTED_TEXT);
    }

    private void togglePasswordMode() {
        if (field == null) return;
        passwordMode = !passwordMode;
        segmentPasswordMode = passwordMode;
        revealed = false;
        applySegmentInputType();
        localErrorKind = 0;
        field.requestFocus();
        updateSegmentButtons();
        refreshNote();
    }

    private void toggleReveal() {
        if (!passwordMode || field == null) return;
        revealed = !revealed;
        // Only transformation changes: inputType, focus and restart stay untouched.
        applyTransformationOnly();
        updateSegmentButtons();
        refreshNote();
    }

    private void sendSegment() {
        if (field == null) return;
        Editable editable = field.getText();
        if (BaseInputConnection.getComposingSpanStart(editable) >= 0) {
            showLocalError(1);
            return;
        }
        String text = editable.toString();
        if (text.isEmpty()) {
            updateSegmentButtons();
            return; // Empty send is disabled at both UI and logic level (never LF).
        }
        if (text.length() > MAX_UTF16) {
            showLocalError(2);
            return;
        }
        if (hasControl(text)) {
            showLocalError(3);
            return;
        }
        long seq = sendSeq++;
        messages.add("send:" + seq + ":" + text);
        field.setText("");
        if (!passwordMode) savedSegmentDraft = "";
        localErrorKind = 0;
        updateSegmentButtons();
        refreshNote();
    }

    private View segmentBar() {
        LinearLayout root = new LinearLayout(activity);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(0xff131923);
        root.setPadding(dp(8), dp(4), dp(8), dp(6));

        passwordMode = segmentPasswordMode;
        revealed = false;

        LinearLayout row1 = new LinearLayout(activity);
        row1.setGravity(Gravity.CENTER_VERTICAL);
        root.addView(row1, new LinearLayout.LayoutParams(-1, -2));

        field = new EditText(activity);
        field.setTextSize(15);
        field.setSingleLine(true);
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        field.setFilters(new InputFilter[]{UTF16_LIMIT});
        applySegmentInputType();
        if (!passwordMode && !savedSegmentDraft.isEmpty()) {
            field.setText(savedSegmentDraft);
            field.setSelection(field.getText().length());
        }
        field.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override public void afterTextChanged(Editable s) {
                if (localErrorKind != 0) localErrorKind = 0;
                updateSegmentButtons();
                refreshNote();
            }
        });
        field.setOnEditorActionListener((v, action, event) -> {
            if (action != EditorInfo.IME_ACTION_SEND && action != EditorInfo.IME_ACTION_DONE
                    && action != EditorInfo.IME_ACTION_UNSPECIFIED) return false;
            if (event == null || event.getAction() == KeyEvent.ACTION_DOWN) sendSegment();
            return true;
        });
        row1.addView(field, new LinearLayout.LayoutParams(0, dp(48), 1f));

        sendButton = button(row1, UiStrings.send(), UiStrings.sendDraftToRemote(),
                ACCENT_TEXT, v -> sendSegment());
        closeButton = button(row1, UiStrings.close(), UiStrings.closeKeyboardDraftDesc(),
                MUTED_TEXT, v -> dismissFromUser());

        // Remote keys live in their own labelled row and never edit the local draft.
        LinearLayout row2 = new LinearLayout(activity);
        row2.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams r2lp = new LinearLayout.LayoutParams(-1, -2);
        r2lp.setMargins(0, dp(4), 0, 0);
        root.addView(row2, r2lp);
        remoteLabelView = new TextView(activity);
        remoteLabelView.setText(UiStrings.remoteKeysLabel());
        remoteLabelView.setTextSize(12);
        remoteLabelView.setTextColor(WARN_TEXT);
        remoteLabelView.setGravity(Gravity.CENTER_VERTICAL);
        remoteLabelView.setPadding(dp(4), 0, dp(4), 0);
        row2.addView(remoteLabelView, new LinearLayout.LayoutParams(-2, dp(48)));
        remoteBackspaceButton = button(row2, UiStrings.backspace(), UiStrings.remoteBackspaceNoDraftDesc(),
                WARN_TEXT, v -> messages.add("key:bs"));
        remoteEnterButton = button(row2, UiStrings.enter(), UiStrings.remoteEnterNoDraftDesc(),
                WARN_TEXT, v -> messages.add("key:enter"));
        remoteEscButton = button(row2, UiStrings.esc(), UiStrings.remoteEscDesc(),
                WARN_TEXT, v -> messages.add("key:esc"));

        // Password mode, reveal eye and explicit Clear.
        LinearLayout row3 = new LinearLayout(activity);
        row3.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout.LayoutParams r3lp = new LinearLayout.LayoutParams(-1, -2);
        r3lp.setMargins(0, dp(4), 0, 0);
        root.addView(row3, r3lp);
        passwordButton = button(row3, "", UiStrings.togglePasswordModeDesc(),
                ACCENT_TEXT, v -> togglePasswordMode());
        eyeButton = button(row3, "", UiStrings.togglePasswordVisibilityDesc(),
                ACCENT_TEXT, v -> toggleReveal());
        clearButton = button(row3, UiStrings.clear(), UiStrings.clearDraftDesc(),
                MUTED_TEXT, v -> {
                    if (field != null) field.setText("");
                    savedSegmentDraft = "";
                    localErrorKind = 0;
                    updateSegmentButtons();
                    refreshNote();
                });

        noteView = new TextView(activity);
        noteView.setTextSize(12);
        noteView.setMaxLines(3);
        noteView.setPadding(dp(4), dp(4), dp(4), 0);
        root.addView(noteView, new LinearLayout.LayoutParams(-1, -2));

        updateSegmentButtons();
        refreshNote();
        return root;
    }

    // -------------------------------------------------------------------- Direct

    /**
     * Direct keeps a real Editable mirror so the InputConnection contract holds
     * for getTextBeforeCursor/setSelection/composing, and forwards committed
     * diffs (codepoint-based, excluding composing spans) to the remote.
     */
    private final class DirectField extends EditText {
        private boolean inBatch = false;
        private boolean suppressWatch = false;
        private int[] lastCps = new int[0];
        private int lastCaretCp = 0;
        private long lastIcEventTime = -1;
        private int lastIcKey = -1;
        private InputConnection activeBase;

        DirectField() {
            super(activity);
            setFilters(new InputFilter[]{UTF16_LIMIT});
            setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
            addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
                @Override public void afterTextChanged(Editable s) {
                    if (!inBatch && !suppressWatch) {
                        reconcile();
                        trimMirrorIfNeeded();
                    }
                }
            });
        }

        @Override public InputConnection onCreateInputConnection(EditorInfo out) {
            InputConnection base = super.onCreateInputConnection(out);
            if (base == null) return null;
            out.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            out.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING | EditorInfo.IME_ACTION_NONE;
            return new Wrapper(base);
        }

        private Committed readCommitted() {
            Editable e = getText();
            int len = e.length();
            int cs = BaseInputConnection.getComposingSpanStart(e);
            int ce = BaseInputConnection.getComposingSpanEnd(e);
            if (cs < 0 || ce < cs || ce > len) { cs = -1; ce = -1; }
            int sel = Selection.getSelectionStart(e);
            if (sel < 0 || sel > len) sel = len;
            String text;
            int caretUtf;
            if (cs >= 0) {
                StringBuilder sb = new StringBuilder(len - (ce - cs));
                sb.append(e, 0, cs).append(e, ce, len);
                text = sb.toString();
                caretUtf = sel <= cs ? sel : (sel >= ce ? sel - (ce - cs) : cs);
            } else {
                text = e.toString();
                caretUtf = sel;
            }
            if (caretUtf > 0 && caretUtf < text.length()
                    && Character.isHighSurrogate(text.charAt(caretUtf - 1))
                    && Character.isLowSurrogate(text.charAt(caretUtf))) {
                caretUtf--;
            }
            Committed out = new Committed();
            out.cps = cpsOf(text);
            out.caretCp = cpCountBefore(text, caretUtf);
            return out;
        }

        private void refreshSnapshot() {
            Committed now = readCommitted();
            lastCps = now.cps;
            lastCaretCp = now.caretCp;
        }

        /** Emit codepoint diff between last committed mirror and current committed text. */
        private void reconcile() {
            Committed now = readCommitted();
            int[] a = lastCps;
            int[] b = now.cps;
            int p = 0;
            while (p < a.length && p < b.length && a[p] == b[p]) p++;
            int s = 0;
            while (s < a.length - p && s < b.length - p
                    && a[a.length - 1 - s] == b[b.length - 1 - s]) s++;
            int oldEnd = a.length - s;
            int newEnd = b.length - s;
            int oldCaret = Math.max(0, Math.min(lastCaretCp, a.length));
            int bsCount = Math.max(0, Math.min(oldCaret, oldEnd) - p);
            int fdelCount = Math.max(0, oldEnd - Math.max(oldCaret, p));
            for (int i = 0; i < bsCount; i++) messages.add("key:bs");
            for (int i = 0; i < fdelCount; i++) messages.add("key:fdel");
            int insCount = newEnd - p;
            if (insCount > 0) {
                String ins = new String(b, p, insCount);
                if (!hasControl(ins)) messages.add("text:" + ins);
            }
            lastCps = now.cps;
            lastCaretCp = now.caretCp;
        }

        /** Keep the mirror bounded without emitting remote deletes. */
        private void trimMirrorIfNeeded() {
            Editable e = getText();
            if (e.length() <= 2048 || BaseInputConnection.getComposingSpanStart(e) >= 0) return;
            int sel = Selection.getSelectionStart(e);
            if (sel < 0) return;
            int cut = Math.min(e.length() - 1024, Math.max(0, sel - 256));
            if (cut <= 0) return;
            if (cut < e.length() && Character.isLowSurrogate(e.charAt(cut))
                    && Character.isHighSurrogate(e.charAt(cut - 1))) cut++;
            suppressWatch = true;
            try {
                e.delete(0, cut);
                Selection.setSelection(e, Math.max(0, sel - cut));
            } finally {
                suppressWatch = false;
            }
            refreshSnapshot();
        }

        private boolean runEdit(EditOp op) {
            inBatch = true;
            try {
                return op.run();
            } finally {
                inBatch = false;
                reconcile();
                trimMirrorIfNeeded();
            }
        }

        private boolean isComposing() {
            return BaseInputConnection.getComposingSpanStart(getText()) >= 0;
        }

        /**
         * Codepoint-aligned surrounding deletion. `beforeParam`/`afterParam` are
         * UTF-16 code units unless `codePointsMode`, and counts sent to the host
         * are whole codepoints (never splits a surrogate pair, never loops on
         * raw UTF-16 units for emoji).
         */
        private boolean deleteSurrounding(int beforeParam, int afterParam, boolean codePointsMode) {
            int b = Math.max(0, Math.min(beforeParam, MAX_UTF16));
            int a = Math.max(0, Math.min(afterParam, MAX_UTF16));
            int bsCount = 0;
            int fdCount = 0;
            inBatch = true;
            suppressWatch = true;
            try {
                Editable e = getText();
                int sel = Selection.getSelectionStart(e);
                if (sel < 0 || sel > e.length()) sel = e.length();
                int start = sel;
                int end = sel;
                if (codePointsMode) {
                    for (int k = 0; k < b && start > 0; k++) {
                        start = prevCpStart(e, start);
                        bsCount++;
                    }
                    for (int k = 0; k < a && end < e.length(); k++) {
                        end += Character.charCount(cpAt(e, end, e.length()));
                        fdCount++;
                    }
                } else {
                    int usedB = 0;
                    while (start > 0) {
                        int p = prevCpStart(e, start);
                        int cc = start - p;
                        if (usedB + cc > b) break;
                        usedB += cc;
                        start = p;
                        bsCount++;
                    }
                    int usedA = 0;
                    while (end < e.length()) {
                        int cc = Character.charCount(cpAt(e, end, e.length()));
                        if (usedA + cc > a) break;
                        usedA += cc;
                        end += cc;
                        fdCount++;
                    }
                }
                // Mirror lacks local context (freshly opened remote field): fall
                // back to the requested count so remote deletion still works.
                if (start == sel) bsCount = b;
                if (end == sel) fdCount = a;
                if (end > sel) e.delete(sel, end);
                if (start < sel) e.delete(start, sel);
                Selection.setSelection(e, start);
            } finally {
                suppressWatch = false;
                inBatch = false;
                refreshSnapshot();
            }
            for (int i = 0; i < bsCount; i++) messages.add("key:bs");
            for (int i = 0; i < fdCount; i++) messages.add("key:fdel");
            return true;
        }

        private boolean handleEditKey(int code) {
            if (code == KeyEvent.KEYCODE_DEL) return deleteSurrounding(1, 0, true);
            if (code == KeyEvent.KEYCODE_FORWARD_DEL) return deleteSurrounding(0, 1, true);
            if (code == KeyEvent.KEYCODE_ESCAPE) {
                messages.add("key:esc");
                return true;
            }
            // ENTER / NUMPAD_ENTER: Enter while composing finishes the composition
            // on the remote (text only, no remote Enter, no truncated pinyin).
            if (isComposing()) {
                InputConnection base = activeBase;
                if (base != null) runEdit(() -> base.finishComposingText());
                return true;
            }
            messages.add(code == KeyEvent.KEYCODE_NUMPAD_ENTER ? "key:kpenter" : "key:enter");
            return true;
        }

        @Override public boolean onKeyDown(int code, KeyEvent event) {
            if (code == lastIcKey && event.getEventTime() == lastIcEventTime) {
                return true; // Already consumed via InputConnection.sendKeyEvent.
            }
            if (isEditKey(code)) return handleEditKey(code);
            if (event.getDeviceId() != KeyCharacterMap.VIRTUAL_KEYBOARD && !isSystemKey(code)) {
                messages.add("pkey:" + code + ":1:" + (event.getRepeatCount() > 0 ? 1 : 0));
                return true;
            }
            return super.onKeyDown(code, event);
        }

        @Override public boolean onKeyUp(int code, KeyEvent event) {
            if (isEditKey(code)) return true;
            if (event.getDeviceId() != KeyCharacterMap.VIRTUAL_KEYBOARD && !isSystemKey(code)) {
                messages.add("pkey:" + code + ":0:0");
                return true;
            }
            return super.onKeyUp(code, event);
        }

        private final class Wrapper extends InputConnectionWrapper {
            private final InputConnection base;

            Wrapper(InputConnection target) {
                super(target, true);
                base = target;
                DirectField.this.activeBase = target;
            }

            @Override public boolean commitText(CharSequence text, int position) {
                if (text != null && (text.toString().equals("\n") || text.toString().equals("\r"))) {
                    messages.add("key:enter");
                    return true;
                }
                return DirectField.this.runEdit(() -> base.commitText(text, position));
            }

            @Override public boolean setComposingText(CharSequence text, int position) {
                return DirectField.this.runEdit(() -> base.setComposingText(text, position));
            }

            @Override public boolean finishComposingText() {
                return DirectField.this.runEdit(() -> base.finishComposingText());
            }

            @Override public boolean deleteSurroundingText(int before, int after) {
                return deleteSurrounding(before, after, false);
            }

            @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                return deleteSurrounding(before, after, true);
            }

            @Override public boolean performEditorAction(int action) {
                if (action == EditorInfo.IME_ACTION_NONE || action == EditorInfo.IME_ACTION_UNSPECIFIED) {
                    return super.performEditorAction(action);
                }
                if (isComposing()) {
                    DirectField.this.runEdit(() -> base.finishComposingText());
                } else {
                    messages.add("key:enter");
                }
                return true;
            }

            @Override public boolean sendKeyEvent(KeyEvent event) {
                int code = event.getKeyCode();
                if (!isEditKey(code)) {
                    // Unhandled keys (arrows, Tab, function keys, ...) stay standard.
                    return super.sendKeyEvent(event);
                }
                DirectField.this.lastIcEventTime = event.getEventTime();
                DirectField.this.lastIcKey = code;
                if (event.getAction() != KeyEvent.ACTION_DOWN) return true;
                return handleEditKey(code);
            }
        }
    }

    private View directBar() {
        LinearLayout bar = new LinearLayout(activity);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setBackgroundColor(0xff131923);
        noteView = new TextView(activity);
        noteView.setTextSize(12);
        noteView.setMaxLines(3);
        noteView.setTextColor(MUTED_TEXT);
        noteView.setPadding(dp(12), dp(4), dp(4), dp(4));
        bar.addView(noteView, new LinearLayout.LayoutParams(0, -2, 1f));
        remoteBackspaceButton = button(bar, UiStrings.backspace(), UiStrings.remoteBackspaceDesc(),
                ACCENT_TEXT, v -> messages.add("key:bs"));
        remoteEnterButton = button(bar, UiStrings.enter(), UiStrings.remoteEnterDesc(),
                ACCENT_TEXT, v -> messages.add("key:enter"));
        closeButton = button(bar, UiStrings.done(), UiStrings.closeKeyboard(),
                ACCENT_TEXT, v -> dismissFromUser());
        DirectField directField = new DirectField();
        directField.setAlpha(0f);
        bar.addView(directField, new LinearLayout.LayoutParams(1, 1));
        field = directField;
        return bar;
    }

    @Override public void run() {
        if (activity.isFinishing() || activity.isDestroyed()) {
            notifyClosed();
            return;
        }
        dialog = new Dialog(activity, android.R.style.Theme_Material_Dialog_NoActionBar);
        dialog.setOnDismissListener(d -> {
            saveDraftOnClose();
            clearOpenInstance();
            if (!closingFromRust) notifyClosed();
        });
        dialog.setCanceledOnTouchOutside(direct);
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.clearFlags(LayoutParams.FLAG_DIM_BEHIND);
        window.setGravity(Gravity.BOTTOM);
        window.setSoftInputMode(LayoutParams.SOFT_INPUT_ADJUST_RESIZE
                | LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
        dialog.setContentView(direct ? directBar() : segmentBar());
        window.setLayout(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
        field.requestFocus();
        dialog.show();
        openInstance = new WeakReference<>(this);
        field.post(() -> {
            if (dialog != null && dialog.isShowing() && field != null) {
                activity.getSystemService(android.view.inputmethod.InputMethodManager.class)
                        .showSoftInput(field, 0);
            }
        });
    }
}
