package cool.cnb.yonder;

import android.app.Activity;
import android.app.Dialog;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.text.InputFilter;
import android.text.InputType;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowManager.LayoutParams;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * The phone's keyboard, in the one of the two styles the controller offers.
 *
 * <p>In the segment style the editor collects a string in a field of its own
 * and hands it over whole when the user presses send; that is the safe way to
 * type a password without seeing it appear on the remote screen one key at a
 * time.
 *
 * <p>In the direct style there is no field in the middle at all: a zero-size
 * EditText keeps an InputConnection open, and every composition the keyboard
 * commits is handed to the host as it is typed — the way a remote console does
 * it. Borrowed keys (backspace, enter) travel the same path.
 *
 * <p>The queue carries plain strings: "\b" is a backspace, "\n" an enter,
 * anything else is text, and an empty string means the editor was dismissed.
 */
public final class RemoteEditor implements Runnable {
    private final Activity activity;
    private final boolean clipboard;
    private final boolean direct;
    private final boolean local;
    private final ConcurrentLinkedQueue<String> messages = new ConcurrentLinkedQueue<>();
    private Dialog dialog;
    private EditText field;

    public RemoteEditor(Activity activity, boolean clipboard, boolean direct, boolean local) {
        this.activity = activity;
        this.clipboard = clipboard;
        this.direct = direct;
        this.local = local;
        activity.runOnUiThread(this);
    }

    // Called from the Rust event loop; an empty string closes this instance.
    public String poll() { return messages.poll(); }
    public void close() { activity.runOnUiThread(() -> { if (dialog != null) dialog.dismiss(); }); }

    private void button(LinearLayout bar, String title, View.OnClickListener listener) {
        Button b = new Button(activity, null, android.R.attr.borderlessButtonStyle);
        b.setText(title);
        b.setTextSize(14);
        b.setTextColor(0xff82dcd5);
        b.setMinimumWidth(0);
        b.setMinWidth(0);
        b.setPadding(0, 0, 0, 0);
        b.setOnClickListener(listener);
        bar.addView(b, Math.round(48 * activity.getResources().getDisplayMetrics().density), -2);
    }

    private void send() {
        String text = field.getText().toString();
        if (text.isEmpty()) {
            messages.add("\n");
            return;
        }
        if (text.indexOf(0) >= 0 || text.indexOf(8) >= 0) return;
        boolean paste = text.length() > 32 || !text.matches("[ -~]+");
        if (paste && !clipboard) {
            Toast.makeText(activity, "中文或长文本需要远端剪贴板权限", Toast.LENGTH_SHORT).show();
            return;
        }
        messages.add(text);
        field.setText("");
    }

    /**
     * Keeps the keyboard connected with no visible field: what the keyboard
     * commits leaves for the host rather than filling this text box.
     */
    private final class DirectField extends EditText {
        DirectField() {
            super(activity);
        }

        @Override public InputConnection onCreateInputConnection(EditorInfo out) {
            InputConnection base = super.onCreateInputConnection(out);
            if (base == null) return null;
            out.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD;
            out.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
                    | (local ? EditorInfo.IME_ACTION_DONE : EditorInfo.IME_ACTION_NONE);
            return new Wrapper(base);
        }

        /** Anything that reaches this field belongs to the host instead. */
        @Override public boolean onKeyDown(int code, KeyEvent event) {
            return forwardKey(code, event) || super.onKeyDown(code, event);
        }

        private boolean forwardKey(int code, KeyEvent event) {
            if (code == KeyEvent.KEYCODE_DEL) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) messages.add("\b");
                return true;
            }
            if (code == KeyEvent.KEYCODE_ENTER) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) messages.add("\n");
                return true;
            }
            if (local && event.getAction() == KeyEvent.ACTION_DOWN) {
                int unicode = event.getUnicodeChar(event.getMetaState());
                if (unicode > 0) {
                    messages.add(new String(Character.toChars(unicode)));
                    return true;
                }
            }
            return false;
        }

        private final class Wrapper extends InputConnectionWrapper {
            Wrapper(InputConnection target) { super(target, true); }

            @Override public boolean commitText(CharSequence text, int position) {
                if (text != null && text.length() > 0) messages.add(text.toString());
                // Nothing is kept on this side: the host already has it.
                return true;
            }

            @Override public boolean setComposingText(CharSequence text, int position) {
                // Composing happens in the keyboard's own strip, not here: a
                // draft must never be sent, only what the keyboard commits.
                return true;
            }

            @Override public boolean finishComposingText() { return true; }

            @Override public boolean deleteSurroundingText(int before, int after) {
                for (int i = 0; i < before; i++) messages.add("\b");
                return true;
            }

            @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                for (int i = 0; i < before; i++) messages.add("\b");
                return true;
            }

            @Override public boolean performEditorAction(int action) {
                if (action != EditorInfo.IME_ACTION_NONE) {
                    messages.add("\n");
                    return true;
                }
                return false;
            }

            @Override public boolean sendKeyEvent(KeyEvent event) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) {
                    int code = event.getKeyCode();
                    if (code == KeyEvent.KEYCODE_DEL) { messages.add("\b"); return true; }
                    if (code == KeyEvent.KEYCODE_ENTER) { messages.add("\n"); return true; }
                    if (local) {
                        int unicode = event.getUnicodeChar(event.getMetaState());
                        if (unicode > 0) {
                            messages.add(new String(Character.toChars(unicode)));
                            return true;
                        }
                    }
                }
                return true;
            }
        }
    }

    /** The bar shown in the direct style: what is happening, and the way out. */
    private View directBar() {
        LinearLayout bar = new LinearLayout(activity);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setBackgroundColor(0xff131923);
        TextView note = new TextView(activity);
        note.setText(local ? "输入中：键盘内容会填入输入框" : "直输中：按键直接送到远端");
        note.setTextSize(14);
        note.setTextColor(0xff9ca7b8);
        note.setPadding(Math.round(14 * activity.getResources().getDisplayMetrics().density), 0, 0, 0);
        bar.addView(note, new LinearLayout.LayoutParams(0, -2, 1));
        button(bar, "退格", v -> messages.add("\b"));
        if (!local) button(bar, "回车", v -> messages.add("\n"));
        button(bar, "完成", v -> dialog.dismiss());
        DirectField field = new DirectField();
        field.setAlpha(0f);
        field.setWidth(1);
        field.setHeight(1);
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        field.setSingleLine();
        bar.addView(field, new LinearLayout.LayoutParams(1, 1));
        bar.setTag(field);
        return bar;
    }

    @Override public void run() {
        if (activity.isFinishing() || activity.isDestroyed()) { messages.add(""); return; }
        dialog = new Dialog(activity, android.R.style.Theme_Material_Dialog_NoActionBar);
        dialog.setOnDismissListener(d -> messages.add(""));
        dialog.setCanceledOnTouchOutside(direct);
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.clearFlags(LayoutParams.FLAG_DIM_BEHIND);
        window.setGravity(Gravity.BOTTOM);
        window.setSoftInputMode(LayoutParams.SOFT_INPUT_ADJUST_RESIZE | LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
        if (direct) {
            View bar = directBar();
            dialog.setContentView(bar);
            window.setLayout(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
            field = (EditText) bar.getTag();
            field.requestFocus();
            dialog.show();
            field.post(() -> {
                if (dialog.isShowing()) {
                    activity.getSystemService(android.view.inputmethod.InputMethodManager.class)
                            .showSoftInput(field, 0);
                }
            });
            return;
        }
        LinearLayout bar = new LinearLayout(activity);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setBackgroundColor(0xff131923);
        field = new EditText(activity);
        field.setSingleLine();
        field.setHint(clipboard ? "中文及长文本将覆盖远端剪贴板" : "英文、数字或符号");
        field.setTextSize(15);
        field.setInputType(InputType.TYPE_CLASS_TEXT);
        field.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        field.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN
                | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING | EditorInfo.IME_ACTION_SEND);
        field.setFilters(new InputFilter[]{new InputFilter.LengthFilter(4096)});
        field.setOnEditorActionListener((v, action, event) -> {
            if (event == null || event.getAction() == KeyEvent.ACTION_DOWN) send();
            return true;
        });
        bar.addView(field, new LinearLayout.LayoutParams(0, -2, 1));
        button(bar, "退格", v -> messages.add("\b"));
        button(bar, "回车", v -> messages.add("\n"));
        button(bar, "发送", v -> send());
        button(bar, "关闭", v -> dialog.dismiss());
        dialog.setContentView(bar);
        window.setLayout(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
        field.requestFocus();
        dialog.show();
        field.post(() -> {
            if (dialog.isShowing()) {
                activity.getSystemService(android.view.inputmethod.InputMethodManager.class)
                        .showSoftInput(field, 0);
            }
        });
    }
}
