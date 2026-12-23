package cool.cnb.yonder;

import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.StatFs;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Translucent proxy Activity for SAF ACTION_OPEN_DOCUMENT.
 *
 * Result JSON contract (drained via pollResults):
 * {"requestId":"...","status":"ok|partial|error|cancelled|aborted","errorCode":"...",
 *  "skipped":N,"failed":M,"files":[{"path":"...","name":"...","size":123}]}
 * `skipped` = count of URIs truncated above MAX_FILES (200) ONLY.
 * `failed`  = count of per-item copy failures (failed items are NOT added to files[]).
 * `size` in files[] is the actual number of bytes written (0-byte files are kept).
 */
public class BridgeActivity extends Activity {
    private static final int REQUEST_CODE_OPEN = 4101;
    private static final int MAX_FILES = 200;
    private static final long MIN_FREE_BYTES = 64L * 1024L * 1024L;
    private static final int MAX_NAME_UTF8_BYTES = 180;

    private static final ConcurrentLinkedQueue<String> RESULTS =
            new ConcurrentLinkedQueue<String>();

    private String requestId = "unknown";
    private String stagingDir;
    private String batchUuid = UUID.randomUUID().toString();
    private volatile boolean finishedResult = false;
    private volatile boolean userCancelled = false;
    private volatile boolean launched = false;

    public static String[] pollResults() {
        ArrayList<String> out = new ArrayList<String>();
        String item;
        while ((item = RESULTS.poll()) != null) {
            out.add(item);
        }
        return out.toArray(new String[0]);
    }

    public static int queuedResults() {
        return RESULTS.size();
    }

    public static boolean startOpenDocuments(Activity caller, String requestId,
                                             String stagingBatchDir, String mimeType,
                                             boolean allowMultiple) {
        if (caller == null) {
            return false;
        }
        try {
            Intent intent = new Intent(caller, BridgeActivity.class);
            intent.putExtra("requestId", requestId);
            intent.putExtra("stagingDir", stagingBatchDir);
            intent.putExtra("mime",
                    (mimeType == null || mimeType.length() == 0) ? "*/*" : mimeType);
            intent.putExtra("multiple", allowMultiple);
            caller.startActivity(intent);
            return true;
        } catch (Exception e) {
            return false;
        }
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        Intent src = getIntent();
        String mime = "*/*";
        boolean allowMultiple = false;
        if (src != null) {
            String r = src.getStringExtra("requestId");
            if (r != null && r.length() > 0) {
                requestId = r;
            }
            stagingDir = src.getStringExtra("stagingDir");
            String m = src.getStringExtra("mime");
            if (m != null && m.length() > 0) {
                mime = m;
            }
            allowMultiple = src.getBooleanExtra("multiple", false);
        }
        if (saved != null) {
            String savedReq = saved.getString("requestId");
            if (savedReq != null && savedReq.length() > 0) {
                requestId = savedReq;
            }
            if (saved.getBoolean("launched", false)) {
                postResultAndFinish(buildResultJson(requestId, "cancelled", "recreated",
                        0, 0, "[]"));
                return;
            }
        }

        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.setType(mime);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, allowMultiple);
        try {
            startActivityForResult(intent, REQUEST_CODE_OPEN);
            launched = true;
        } catch (Exception e) {
            postResultAndFinish(buildResultJson(requestId, "error", "no_picker",
                    0, 0, "[]"));
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putBoolean("launched", launched);
        outState.putString("requestId", requestId);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQUEST_CODE_OPEN) {
            postResultAndFinish(buildResultJson(requestId, "cancelled", "cancelled",
                    0, 0, "[]"));
            return;
        }
        if (resultCode != RESULT_OK || data == null) {
            postResultAndFinish(buildResultJson(requestId, "cancelled", "cancelled",
                    0, 0, "[]"));
            return;
        }
        // Preserve order, deduplicate by Uri string, cap at MAX_FILES.
        LinkedHashSet<String> seen = new LinkedHashSet<String>();
        Uri single = data.getData();
        if (single != null) {
            seen.add(single.toString());
        }
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                ClipData.Item item = clip.getItemAt(i);
                if (item != null && item.getUri() != null) {
                    seen.add(item.getUri().toString());
                }
            }
        }
        List<Uri> uris = new ArrayList<Uri>();
        long skipped = 0;
        for (String s : seen) {
            if (uris.size() >= MAX_FILES) {
                skipped++;
            } else {
                uris.add(Uri.parse(s));
            }
        }
        if (uris.isEmpty()) {
            postResultAndFinish(buildResultJson(requestId, "cancelled", "cancelled",
                    skipped, 0, "[]"));
            return;
        }

        // Copy ALL streams on a worker thread BEFORE finishing, because temporary URI
        // grants bound to this Activity token may be revoked as soon as it finishes.
        final List<Uri> finalUris = uris;
        final String finalReq = requestId;
        final long finalSkipped = skipped;
        final File rootDir = (stagingDir != null && stagingDir.length() > 0)
                ? new File(stagingDir)
                : new File(getFilesDir(), ".saf-staging");
        final File batchRoot = new File(rootDir, batchUuid);

        new Thread(new Runnable() {
            @Override
            public void run() {
                copyAllOnWorker(rootDir, batchRoot, finalUris, finalReq, finalSkipped);
            }
        }, "yonder-saf-copy").start();
    }

    private void copyAllOnWorker(final File rootDir, final File batchRoot,
                                 final List<Uri> uris, final String req,
                                 final long skipped) {
        String json;
        try {
            if ((rootDir.exists() && !rootDir.isDirectory())
                    || (!rootDir.mkdirs() && !rootDir.isDirectory())
                    || (batchRoot.exists() && !batchRoot.isDirectory())
                    || (!batchRoot.mkdirs() && !batchRoot.isDirectory())) {
                json = buildResultJson(req, "error", "staging_failed", skipped, 0, "[]");
            } else {
                StringBuilder filesJson = new StringBuilder("[");
                int copiedCount = 0;
                int failedCount = 0;
                String firstErrorCode = null;
                for (int i = 0; i < uris.size(); i++) {
                    Uri uri = uris.get(i);
                    String rawName = null;
                    long expectedSize = -1L;
                    Cursor cursor = null;
                    try {
                        if (uri != null) {
                            cursor = getContentResolver().query(
                                    uri,
                                    new String[]{
                                            OpenableColumns.DISPLAY_NAME,
                                            OpenableColumns.SIZE
                                    },
                                    null, null, null);
                            if (cursor != null && cursor.moveToFirst()) {
                                int nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                                if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                                    rawName = cursor.getString(nameIdx);
                                }
                                int sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE);
                                if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                                    try {
                                        expectedSize = cursor.getLong(sizeIdx);
                                    } catch (Exception ignored) {
                                        expectedSize = -1L;
                                    }
                                }
                            }
                        }
                    } catch (Exception ignored) {
                        // Fallback name/size below.
                    } finally {
                        if (cursor != null) {
                            try {
                                cursor.close();
                            } catch (Exception ignored) {
                            }
                        }
                    }
                    if (rawName == null || rawName.length() == 0) {
                        rawName = "document-" + (i + 1);
                    }
                    String safeName = sanitizeName(rawName);
                    File itemDir = new File(batchRoot,
                            Integer.toHexString(i) + "_"
                                    + UUID.randomUUID().toString().substring(0, 8));
                    if (!itemDir.mkdirs() && !itemDir.isDirectory()) {
                        failedCount++;
                        if (firstErrorCode == null) {
                            firstErrorCode = "io_failed";
                        }
                        continue;
                    }
                    long[] writtenHolder = new long[1];
                    String errCode = copyOne(uri, itemDir, expectedSize, safeName, writtenHolder);
                    if (errCode == null) {
                        File outFile = new File(itemDir, safeName);
                        if (copiedCount > 0) {
                            filesJson.append(',');
                        }
                        filesJson.append("{\"path\":")
                                .append(jsonQuote(outFile.getAbsolutePath()))
                                .append(",\"name\":")
                                .append(jsonQuote(safeName))
                                .append(",\"size\":")
                                .append(writtenHolder[0])
                                .append('}');
                        copiedCount++;
                    } else {
                        try {
                            itemDir.delete();
                        } catch (Exception ignored) {
                        }
                        failedCount++;
                        if (firstErrorCode == null) {
                            firstErrorCode = errCode;
                        }
                    }
                }
                filesJson.append(']');
                String status = failedCount == 0
                        ? "ok" : (copiedCount > 0 ? "partial" : "error");
                String errorCode = failedCount == 0
                        ? "" : (firstErrorCode != null ? firstErrorCode : "io_failed");
                json = buildResultJson(req, status, errorCode, skipped, failedCount,
                        filesJson.toString());
            }
        } catch (Throwable t) {
            json = buildResultJson(req, "error", "io_failed", skipped, uris.size(), "[]");
        }
        final String resultJson = json;
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                deliverOnce(resultJson);
                finishQuietly();
            }
        });
    }

    /** Returns null on success, otherwise a machine error code. */
    private String copyOne(Uri uri, File itemDir, long expectedSize, String safeName,
                           long[] writtenHolder) {
        if (uri == null) {
            return "invalid_uri";
        }
        try {
            StatFs sf = new StatFs(itemDir.getAbsolutePath());
            long avail = sf.getAvailableBytes();
            long need = (expectedSize > 0 ? expectedSize : 0L) + MIN_FREE_BYTES;
            if (avail < need) {
                return "no_space";
            }
        } catch (Exception ignored) {
            // If StatFs fails, fall through and let stream copy detect ENOSPC.
        }

        File outFile = new File(itemDir, safeName);
        InputStream in = null;
        FileOutputStream out = null;
        boolean ok = false;
        long written = 0L;
        try {
            in = getContentResolver().openInputStream(uri);
            if (in == null) {
                return "uri_unreadable";
            }
            out = new FileOutputStream(outFile);
            byte[] buf = new byte[64 * 1024];
            int n;
            while ((n = in.read(buf)) != -1) {
                if (n > 0) {
                    out.write(buf, 0, n);
                    written += n;
                }
            }
            out.flush();
            ok = true;
            writtenHolder[0] = written;
            return null;
        } catch (Exception e) {
            return "io_failed";
        } finally {
            if (out != null) {
                try {
                    out.close();
                } catch (Exception ignored) {
                }
            }
            if (in != null) {
                try {
                    in.close();
                } catch (Exception ignored) {
                }
            }
            if (!ok) {
                try {
                    outFile.delete();
                } catch (Exception ignored) {
                }
            }
        }
    }

    /**
     * Same rule as Rust saf_plan::sanitize_name:
     * - Replace / \ : * ? " < > | and control chars (incl. ISO control) with '_'.
     * - Strip trailing spaces and dots.
     * - "", ".", ".." -> "document".
     * - UTF-8 length <= 180 bytes; when truncating, keep extension (last '.' with index > 0
     *   and extension UTF-8 length <= 20) and never split a Unicode code point.
     */
    static String sanitizeName(String raw) {
        String base = (raw == null) ? "" : raw;
        StringBuilder cleaned = new StringBuilder();
        for (int i = 0; i < base.length(); ) {
            int cp = base.codePointAt(i);
            i += Character.charCount(cp);
            if (cp == '/' || cp == '\\' || cp == ':' || cp == '*' || cp == '?'
                    || cp == '"' || cp == '<' || cp == '>' || cp == '|'
                    || cp < 0x20 || Character.isISOControl(cp)) {
                cleaned.append('_');
            } else {
                cleaned.appendCodePoint(cp);
            }
        }
        String name = cleaned.toString();
        while (name.endsWith(" ") || name.endsWith(".")) {
            name = name.substring(0, name.length() - 1);
        }
        if (name.length() == 0 || name.equals(".") || name.equals("..")) {
            name = "document";
        }
        if (utf8Length(name) <= MAX_NAME_UTF8_BYTES) {
            return name;
        }
        String stem = name;
        String ext = "";
        int dot = name.lastIndexOf('.');
        if (dot > 0) {
            String candExt = name.substring(dot);
            if (utf8Length(candExt) <= 20) {
                stem = name.substring(0, dot);
                ext = candExt;
            }
        }
        int stemBudget = MAX_NAME_UTF8_BYTES - utf8Length(ext);
        String out = truncateUtf8(stem, stemBudget) + ext;
        if (utf8Length(out) > MAX_NAME_UTF8_BYTES) {
            out = truncateUtf8(out, MAX_NAME_UTF8_BYTES);
        }
        return out.length() == 0 ? "document" : out;
    }

    private static int utf8Length(String s) {
        return s.getBytes(StandardCharsets.UTF_8).length;
    }

    private static String truncateUtf8(String s, int maxBytes) {
        StringBuilder sb = new StringBuilder();
        int used = 0;
        for (int i = 0; i < s.length(); ) {
            int cp = s.codePointAt(i);
            i += Character.charCount(cp);
            int w = cp < 0x80 ? 1 : (cp < 0x800 ? 2 : (cp < 0x10000 ? 3 : 4));
            if (used + w > maxBytes) {
                break;
            }
            sb.appendCodePoint(cp);
            used += w;
        }
        return sb.toString();
    }

    @Override
    public void onBackPressed() {
        userCancelled = true;
        deliverOnce(buildResultJson(requestId, "cancelled", "user_back", 0, 0, "[]"));
        finishQuietly();
    }

    @Override
    protected void onDestroy() {
        if (!finishedResult) {
            deliverOnce(buildResultJson(requestId,
                    userCancelled ? "cancelled" : "aborted",
                    userCancelled ? "user_back" : "activity_destroyed",
                    0, 0, "[]"));
        }
        super.onDestroy();
    }

    private synchronized boolean deliverOnce(String json) {
        if (finishedResult) {
            return false;
        }
        finishedResult = true;
        RESULTS.offer(json);
        return true;
    }

    private void postResultAndFinish(String json) {
        deliverOnce(json);
        finishQuietly();
    }

    private void finishQuietly() {
        try {
            finish();
            overridePendingTransition(0, 0);
        } catch (Exception ignored) {
        }
    }

    private static String jsonQuote(String s) {
        return "\"" + jsonEscape(s) + "\"";
    }

    private static String buildResultJson(String requestId, String status, String errorCode,
                                          long skipped, long failed, String filesJson) {
        return "{\"requestId\":" + jsonQuote(requestId)
                + ",\"status\":" + jsonQuote(status)
                + ",\"errorCode\":" + jsonQuote(errorCode)
                + ",\"skipped\":" + skipped
                + ",\"failed\":" + failed
                + ",\"files\":" + (filesJson == null ? "[]" : filesJson)
                + "}";
    }

    private static String jsonEscape(String s) {
        if (s == null) {
            return "";
        }
        StringBuilder sb = new StringBuilder(s.length() + 8);
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"':
                    sb.append("\\\"");
                    break;
                case '\\':
                    sb.append("\\\\");
                    break;
                case '\b':
                    sb.append("\\b");
                    break;
                case '\f':
                    sb.append("\\f");
                    break;
                case '\n':
                    sb.append("\\n");
                    break;
                case '\r':
                    sb.append("\\r");
                    break;
                case '\t':
                    sb.append("\\t");
                    break;
                default:
                    if (c < 0x20) {
                        sb.append("\\u00");
                        sb.append(Character.forDigit((c >> 4) & 0xF, 16));
                        sb.append(Character.forDigit(c & 0xF, 16));
                    } else {
                        sb.append(c);
                    }
                    break;
            }
        }
        return sb.toString();
    }
}
