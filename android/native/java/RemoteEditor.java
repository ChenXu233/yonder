package cool.cnb.farwing;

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
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Toast;
import java.util.concurrent.ConcurrentLinkedQueue;

/** Real InputConnection for composing text. Only explicit submissions leave the editor. */
public final class RemoteEditor implements Runnable {
    private final Activity activity;
    private final boolean clipboard;
    private final ConcurrentLinkedQueue<String> messages = new ConcurrentLinkedQueue<>();
    private Dialog dialog;
    private EditText field;

    public RemoteEditor(Activity activity, boolean clipboard) {
        this.activity = activity;
        this.clipboard = clipboard;
        activity.runOnUiThread(this);
    }

    // Called from the Rust event loop; an empty string closes this instance.
    public String poll() { return messages.poll(); }
    public void close() { activity.runOnUiThread(() -> { if (dialog != null) dialog.dismiss(); }); }

    private void button(LinearLayout bar, String title, View.OnClickListener listener) {
        Button b = new Button(activity, null, android.R.attr.borderlessButtonStyle);
        b.setText(title);
        b.setTextSize(14);
        b.setTextColor(0xff9cc9ff);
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

    @Override public void run() {
        if (activity.isFinishing() || activity.isDestroyed()) { messages.add(""); return; }
        dialog = new Dialog(activity, android.R.style.Theme_Material_Dialog_NoActionBar);
        dialog.setOnDismissListener(d -> messages.add(""));
        dialog.setCanceledOnTouchOutside(true);
        Window window = dialog.getWindow();
        window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
        window.clearFlags(LayoutParams.FLAG_DIM_BEHIND);
        window.setGravity(Gravity.BOTTOM);
        window.setSoftInputMode(LayoutParams.SOFT_INPUT_ADJUST_RESIZE | LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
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
