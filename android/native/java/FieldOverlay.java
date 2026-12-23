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
    private Activity activity;
    private FrameLayout content;
    private final InputMethodManager imm;
    private final float density;
    private float baseLeftPx;
    private float baseTopPx;
    private final ConcurrentLinkedQueue<String> events = new ConcurrentLinkedQueue<>();
    /** Insertion order is preserved and drives IME_ACTION_NEXT traversal. */
    private final LinkedHashMap<String, Item> items = new LinkedHashMap<>();
    private final HashSet<String> frameIds = new HashSet<>();

    private static final class Item {
        final OverlayEditText view;
        long lastToken;
        int appliedInputType = Integer.MIN_VALUE;
        int appliedImeOptions = Integer.MIN_VALUE;
        boolean passwordMode;
        boolean showPassword;
        boolean visualInitialized;

        Item(OverlayEditText view) {
            this.view = view;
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
                    if (action == EditorInfo.IME_ACTION_NEXT || action == EditorInfo.IME_ACTION_DONE) {
                        if (isComposingText(OverlayEditText.this)) {
                            base.finishComposingText();
                            return true;
                        }
                        if (action == EditorInfo.IME_ACTION_NEXT) {
                            owner.postEvent("next	" + fieldId);
                        } else {
                            owner.postEvent("submit	" + fieldId);
                        }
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
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public boolean onTextContextMenuItem(int id) {
            if (passwordMode && (id == android.R.id.cut || id == android.R.id.copy
                    || id == android.R.id.copyUrl)) {
                return true;
            }
            return super.onTextContextMenuItem(id);
        }

        @Override
        public boolean onKeyDown(int keyCode, KeyEvent event) {
            if (passwordMode && event != null && event.isCtrlPressed()
                    && (keyCode == KeyEvent.KEYCODE_C || keyCode == KeyEvent.KEYCODE_X)) {
                return true;
            }
            return super.onKeyDown(keyCode, event);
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

    public FieldOverlay(Activity activity) {
        this.activity = activity;
        this.content = activity != null
                ? (FrameLayout) activity.getWindow().getDecorView().findViewById(android.R.id.content)
                : null;
        this.imm = activity != null
                ? (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE)
                : null;
        this.density = activity != null
                ? activity.getResources().getDisplayMetrics().density
                : 1f;
        if (activity != null && activity.getWindow() != null) {
            // Fixed early (never on first typing): ADJUST_NOTHING + STATE_UNCHANGED;
            // local keyboard avoidance is driven manually from InsetsBridge.
            activity.getWindow().setSoftInputMode(
                    android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING
                            | android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_UNCHANGED);
        }
    }

    private native void nativeWake();

    private void postEvent(String line) {
        events.add(line);
        try {
            nativeWake();
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    public void beginFrame() {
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

    public void upsert(String id, float x, float y, float w, float h, String text, long textToken,
                       String hint, String contentDesc, int inputType, int imeOptions,
                       String autofillHint, boolean passwordMode, boolean showPassword,
                       boolean focused, boolean enabled, float textSizeSp,
                       int textColor, int hintColor) {
        if (activity == null || content == null || id == null) {
            return;
        }
        frameIds.add(id);
        Item item = items.get(id);
        boolean created = item == null;
        if (created) {
            OverlayEditText view = new OverlayEditText(this, id, activity);
            attachCallbacks(view, id);
            item = new Item(view);
            items.put(id, item);
        }
        final OverlayEditText view = item.view;
        view.passwordMode = passwordMode;

        // 1. Position: x/y arrive in window px (egui viewport origin); convert to content child margins.
        int left = Math.round(x - baseLeftPx);
        int top = Math.round(y - baseTopPx);
        int width = Math.round(w);
        int height = Math.round(h);
        FrameLayout.LayoutParams lp = view.getLayoutParams() instanceof FrameLayout.LayoutParams
                ? (FrameLayout.LayoutParams) view.getLayoutParams()
                : new FrameLayout.LayoutParams(Math.max(0, width), Math.max(0, height));
        lp.gravity = Gravity.TOP | Gravity.LEFT;
        if (created || view.getParent() != content) {
            lp.width = width;
            lp.height = height;
            lp.leftMargin = left;
            lp.topMargin = top;
            content.addView(view, lp);
        } else if (lp.width != width || lp.height != height
                || lp.leftMargin != left || lp.topMargin != top) {
            lp.width = width;
            lp.height = height;
            lp.leftMargin = left;
            lp.topMargin = top;
            content.updateViewLayout(view, lp);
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
        if (focused && !view.hasFocus() && enabled) {
            view.requestFocus();
        }
        if (!focused && view.hasFocus()) {
            view.clearFocus();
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
                if (!view.internalSet) {
                    postEvent("change\t" + id);
                }
            }
        });
        view.setOnFocusChangeListener(new View.OnFocusChangeListener() {
            @Override
            public void onFocusChange(View v, boolean hasFocus) {
                postEvent((hasFocus ? "focus\t" : "blur\t") + id);
            }
        });
        view.setOnTouchListener(new View.OnTouchListener() {
            @Override
            public boolean onTouch(View v, MotionEvent event) {
                if (event != null && event.getActionMasked() == MotionEvent.ACTION_DOWN
                        && imm != null && activity != null) {
                    imm.showSoftInput(v, InputMethodManager.SHOW_IMPLICIT);
                }
                return false; // keep native cursor placement, handles and magnifier working
            }
        });
        view.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView v, int actionId, KeyEvent event) {
                // Why IME composing Enter can never truncate login here:
                // - event != null means a hardware/delegated key event, not a pure IME action call.
                //   Returning false hands it back to TextView's default handling: while composing,
                //   InputConnection (not TextView.onEditorAction) consumes Enter to commit the
                //   composition, so the text is finalized instead of submitting prematurely.
                // - event == null means the IME explicitly invoked performEditorAction(actionId)
                //   (a real user tap on the IME action button, outside composition).
                if (event != null) {
                    return false;
                }
                // Pure IME performEditorAction: never submit or advance while IME is composing
                // pinyin; finish composition first and consume this action only.
                if (isComposingText(v)) {
                    if (v instanceof OverlayEditText) {
                        android.view.inputmethod.InputConnection ic =
                                ((OverlayEditText) v).activeBase;
                        if (ic != null) {
                            ic.finishComposingText();
                        }
                    }
                    return true;
                }
                if (actionId == EditorInfo.IME_ACTION_NEXT) {
                    // Rust validates source field before focusing the next target via
                    // requestFocusAndKeyboard (keeps keyboard alive, no clearFocus).
                    postEvent("next\t" + id);
                    return true;
                }
                if (actionId == EditorInfo.IME_ACTION_DONE) {
                    postEvent("submit\t" + id);
                    return true;
                }
                return false;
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
            view.setSelection(cur != null ? cur.length() : 0);
        } finally {
            view.internalSet = false;
        }
    }

    public void endFrame() {
        if (activity == null) {
            return;
        }
        boolean removedFocused = false;
        Iterator<Map.Entry<String, Item>> it = items.entrySet().iterator();
        while (it.hasNext()) {
            Map.Entry<String, Item> entry = it.next();
            if (!frameIds.contains(entry.getKey())) {
                OverlayEditText v = entry.getValue().view;
                if (v.hasFocus()) {
                    removedFocused = true;
                }
                if (content != null) {
                    content.removeView(v);
                }
                it.remove();
            }
        }
        if (removedFocused) {
            hideKeyboard();
        }
    }

    public void requestFocusAndKeyboard(String id) {
        if (activity == null || id == null) {
            return;
        }
        Item item = items.get(id);
        if (item != null) {
            item.view.requestFocus();
            if (imm != null) {
                imm.showSoftInput(item.view, InputMethodManager.SHOW_IMPLICIT);
            }
        }
    }

    public void hideKeyboard() {
        if (activity == null) {
            return;
        }
        View focused = content != null ? content.findFocus() : null;
        View decor = activity.getWindow() != null ? activity.getWindow().getDecorView() : null;
        if (focused == null && decor != null) {
            focused = decor.findFocus();
        }
        View tokenView = focused != null ? focused : (content != null ? content : decor);
        if (imm != null && tokenView != null && tokenView.getWindowToken() != null) {
            imm.hideSoftInputFromWindow(tokenView.getWindowToken(), 0);
        }
        if (focused != null) {
            focused.clearFocus();
        }
    }

    public String getText(String id) {
        if (activity == null || id == null) {
            return "";
        }
        Item item = items.get(id);
        if (item == null || item.view.getText() == null) {
            return "";
        }
        return item.view.getText().toString();
    }

    public int getSelectionStart(String id) {
        if (activity == null || id == null) {
            return -1;
        }
        Item item = items.get(id);
        return item != null ? item.view.getSelectionStart() : -1;
    }

    public void setTextWithToken(String id, String text, long textToken) {
        if (activity == null || id == null) {
            return;
        }
        Item item = items.get(id);
        if (item != null) {
            setInternalText(item.view, text);
            item.lastToken = textToken;
        }
    }

    public void setSelection(String id, int start, int end) {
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

    public void cancelAutofill() {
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

    public void destroy() {
        if (activity == null) {
            return;
        }
        hideKeyboard();
        if (content != null) {
            for (Item item : items.values()) {
                content.removeView(item.view);
            }
        }
        items.clear();
        frameIds.clear();
        events.clear();
        content = null;
        activity = null;
    }
}
