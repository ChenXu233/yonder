package cool.cnb.yonder;

import java.util.Locale;

/**
 * Bilingual user-visible strings for Java UI surfaces (no AndroidX, no R.java).
 *
 * <p>Language resolution: explicit override from {@link #setLanguageTag(String)}
 * wins; otherwise {@link Locale#getDefault()}. Language subtag (before '-' or
 * '_') equal to {@code zh} selects Simplified Chinese; anything else selects
 * English. All English strings use ASCII letters/punctuation only (no CJK
 * characters, no CJK/fullwidth punctuation, no curly quotes or ellipsis).
 *
 * <p>Business logic must never branch on these display strings. Protocol codes
 * sent to Rust ({@code text:}, {@code send:}, {@code key:...}) do not live here.
 */
public final class UiStrings {
    private static volatile String overrideTag;

    private UiStrings() {}

    /** Set language override tag (e.g. "zh-CN", "en-US"); null/empty clears override. */
    public static void setLanguageTag(String tag) {
        if (tag == null) {
            overrideTag = null;
            return;
        }
        String trimmed = tag.trim();
        overrideTag = trimmed.isEmpty() ? null : trimmed;
    }

    /** Effective language tag currently used by UiStrings (for diagnostics). */
    public static String languageTag() {
        String tag = overrideTag;
        if (tag == null || tag.isEmpty()) tag = Locale.getDefault().toLanguageTag();
        return tag == null ? "" : tag;
    }

    private static boolean isZh() {
        String tag = languageTag().toLowerCase(Locale.ROOT);
        int cut = tag.length();
        int dash = tag.indexOf('-');
        if (dash >= 0) cut = Math.min(cut, dash);
        int under = tag.indexOf('_');
        if (under >= 0) cut = Math.min(cut, under);
        return "zh".equals(tag.substring(0, cut));
    }

    /** Cosmetic helper for status coloring only (never used for business branches). */
    public static boolean statusLooksLikeError(String status) {
        if (status == null || status.isEmpty()) return false;
        String lower = status.toLowerCase(Locale.ROOT);
        return status.contains("失败") || status.contains("超时")
                || lower.contains("fail") || lower.contains("timed") || lower.contains("error");
    }

    // ------------------------------------------------------------------ Common

    public static String ok() { return isZh() ? "确定" : "OK"; }
    public static String cancel() { return isZh() ? "取消" : "Cancel"; }
    public static String close() { return isZh() ? "关闭" : "Close"; }
    public static String send() { return isZh() ? "发送" : "Send"; }
    public static String clear() { return isZh() ? "清空" : "Clear"; }
    public static String retry() { return isZh() ? "重试" : "Retry"; }
    public static String settings() { return isZh() ? "设置" : "Settings"; }
    public static String done() { return isZh() ? "完成" : "Done"; }
    public static String confirm() { return isZh() ? "确认" : "Confirm"; }

    // -------------------------------------------------------------- RemoteEditor

    public static String sendDraftToRemote() {
        return isZh() ? "发送草稿到远端" : "Send draft to remote";
    }

    public static String closeKeyboardDraftDesc() {
        return isZh() ? "关闭键盘（草稿按规则保留或清空）" : "Close keyboard (draft kept or cleared by mode rules)";
    }

    public static String closeKeyboard() {
        return isZh() ? "完成并收起键盘" : "Close keyboard";
    }

    public static String remoteKeysLabel() {
        return isZh() ? "远端按键" : "Remote keys";
    }

    public static String backspace() { return isZh() ? "退格" : "Backspace"; }
    public static String enter() { return isZh() ? "回车" : "Enter"; }
    public static String esc() { return isZh() ? "Esc" : "Esc"; }

    public static String remoteBackspaceDesc() {
        return isZh() ? "远端退格" : "Remote backspace";
    }

    public static String remoteEnterDesc() {
        return isZh() ? "远端回车" : "Remote Enter";
    }

    public static String remoteBackspaceNoDraftDesc() {
        return isZh() ? "远端退格（不改本地草稿）" : "Remote backspace (does not edit local draft)";
    }

    public static String remoteEnterNoDraftDesc() {
        return isZh() ? "远端回车（不改本地草稿）" : "Remote Enter (does not edit local draft)";
    }

    public static String remoteEscDesc() {
        return isZh() ? "远端 Esc" : "Remote Esc";
    }

    public static String passwordModeOn() { return isZh() ? "密码：开" : "Password: ON"; }
    public static String passwordModeOff() { return isZh() ? "密码：关" : "Password: OFF"; }

    public static String enablePasswordMode() {
        return isZh() ? "开启密码输入模式" : "Enable password mode";
    }

    public static String disablePasswordMode() {
        return isZh() ? "关闭密码输入模式" : "Disable password mode";
    }

    public static String togglePasswordModeDesc() {
        return isZh() ? "切换密码模式" : "Toggle password mode";
    }

    public static String eyeIdle() { return isZh() ? "显隐" : "Eye"; }
    public static String show() { return isZh() ? "显示" : "Show"; }
    public static String hide() { return isZh() ? "隐藏" : "Hide"; }

    public static String eyeDisabledDesc() {
        return isZh() ? "密码模式显隐（先开启密码模式）" : "Password visibility (enable password mode first)";
    }

    public static String showPasswordDesc() {
        return isZh() ? "显示密码" : "Show password";
    }

    public static String hidePasswordDesc() {
        return isZh() ? "隐藏密码" : "Hide password";
    }

    public static String togglePasswordVisibilityDesc() {
        return isZh() ? "显示或隐藏密码" : "Toggle password visibility";
    }

    public static String clearDraftDesc() {
        return isZh() ? "清空本地草稿" : "Clear local draft";
    }

    public static String clipboardReady() {
        return isZh() ? "远端剪贴板可用" : "Remote clipboard available";
    }

    public static String noClipboardPermission() {
        return isZh() ? "无远端剪贴板权限" : "No remote clipboard permission";
    }

    public static String directToRemote() {
        return isZh() ? "直输到远端" : "Direct to remote";
    }

    public static String segmentModeLabel() {
        return isZh() ? "整段输入" : "Segment";
    }

    public static String passwordModeMaskedNote() {
        return isZh() ? "密码模式(掩码)" : "Password (masked)";
    }

    public static String passwordModeVisibleNote() {
        return isZh() ? "密码模式(显示中)" : "Password (visible)";
    }

    public static String directIdleHint() {
        return isZh() ? "组字上屏后发送；关闭键盘不发送草稿" : "Sent on commit; closing the keyboard never sends drafts";
    }

    public static String segmentIdleHint() {
        return isZh()
                ? "纯 ASCII 按键直发不占剪贴板；非 ASCII 走剪贴板将覆盖远端剪贴板"
                : "Printable ASCII uses HID keys; non-ASCII uses clipboard and overwrites the remote clipboard";
    }

    public static String longTextClipboardWarning() {
        return isZh() ? "中文或非 ASCII 文本将覆盖远端剪贴板" : "Chinese or non-ASCII text will overwrite the remote clipboard";
    }

    public static String passwordModeHint() {
        return isZh() ? "密码模式默认掩码，发送原文" : "Password mode is masked locally and sends the original text";
    }

    public static String emptyDraftHint() {
        return isZh() ? "草稿为空，未发送" : "Draft is empty; nothing was sent";
    }

    public static String composingWaitError() {
        return isZh() ? "请先让输入法上屏候选文字，再整段发送" : "Finish keyboard composing before sending";
    }

    public static String draftTooLongError() {
        return isZh() ? "草稿超过 4096 个 UTF-16 码元上限" : "Draft exceeds the 4096 UTF-16 code-unit limit";
    }

    public static String draftControlCharError() {
        return isZh()
                ? "草稿含换行或控制字符，未发送（换行请用“远端按键”里的回车）"
                : "Draft has newline or control characters and was not sent; use Enter under 'Remote keys' for line breaks";
    }

    public static String sendingItems(int count) {
        return String.format(Locale.ROOT, isZh() ? "发送中 %d 项" : "Sending %d item(s)", count);
    }
}
