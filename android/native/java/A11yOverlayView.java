package cool.cnb.yonder;

import android.app.Activity;
import android.content.Context;
import android.graphics.Color;
import android.graphics.Rect;
import android.os.Bundle;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.widget.FrameLayout;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentLinkedQueue;

/**
 * Virtual accessibility tree attached to android.R.id.content for the egui
 * canvas UI (`W-14` P4).
 *
 * - Overrides public getAccessibilityNodeProvider() (never calls hidden
 *   setAccessibilityNodeProvider).
 * - Snapshot is decoded on the caller thread in updateNodes(String) into an
 *   immutable A11ySnapshotCodec.Node[] and swapped into one volatile field;
 *   provider queries never touch JNI, Rust or locks.
 * - performAction / hover never block the Android UI thread: actions are only
 *   pushed onto a ConcurrentLinkedQueue and drained by Rust pollActions().
 * - ACTION_CLICK never injects fake PointerButton events; Rust receives "c\tvid"
 *   and feeds its ClickLatch / internal handlers.
 * - Labels come from Rust (bilingual, never containing the word for "button");
 *   TalkBack learns widget type from framework setClassName. Password nodes
 *   never expose plaintext text and have setPassword(true).
 */
public class A11yOverlayView extends View implements
        AccessibilityManager.AccessibilityStateChangeListener,
        AccessibilityManager.TouchExplorationStateChangeListener {

    // AccessibilityNodeProvider.HOST_VIEW_ID is -1 in AOSP (non-constant field).
    private static final int HOST_VIRTUAL_ID = -1;
    private static final int CUSTOM_ACTION_BASE = 0x100001;
    private static final int FRAMEWORK_ACTION_CLICK = 16;
    private static final int FRAMEWORK_ACTION_LONG_CLICK = 32;
    private static final int FRAMEWORK_ACTION_FOCUS = 1;
    private static final int FRAMEWORK_ACCESSIBILITY_FOCUS = 64;
    private static final int FRAMEWORK_CLEAR_ACCESSIBILITY_FOCUS = 128;
    private static final int FRAMEWORK_ACTION_SET_TEXT = 0x00200000; // 2097152
    private static final String ARG_SET_TEXT = "ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE";
    private static final int MAX_QUEUED_ACTIONS = 256;

    private static volatile boolean sAccessibilityEnabled = false;
    private static volatile boolean sTouchExplorationEnabled = false;

    public static boolean isAccessibilityEnabled() {
        return sAccessibilityEnabled;
    }

    public static boolean isTouchExplorationEnabled() {
        return sTouchExplorationEnabled;
    }

    private volatile Activity activity;
    private AccessibilityManager accessibilityManager;
    private final Provider provider;
    private final ConcurrentLinkedQueue<String> actionQueue =
            new ConcurrentLinkedQueue<String>();

    private volatile A11ySnapshotCodec.Node[] nodes = new A11ySnapshotCodec.Node[0];
    private volatile Map<Integer, String> customLabels = new HashMap<Integer, String>();

    private volatile int hoveredVirtualId = HOST_VIRTUAL_ID;
    private volatile int accessibilityFocusedId = -1;
    private volatile boolean listenersRegistered = false;

    public A11yOverlayView(Activity activity) {
        super(activity);
        this.activity = activity;
        this.provider = new Provider();
        setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_YES);
        setFocusable(false);
        setClickable(false);
        setWillNotDraw(true);
        setBackgroundColor(Color.TRANSPARENT);
        this.accessibilityManager =
                (AccessibilityManager) activity.getSystemService(Context.ACCESSIBILITY_SERVICE);
        refreshAccessibilityFlags();
    }

    @Override
    public AccessibilityNodeProvider getAccessibilityNodeProvider() {
        return provider;
    }

    private volatile boolean attachCompleted;

    public boolean attachToContent() {
        final Activity a = activity;
        if (a == null) {
            return false;
        }
        if (attachCompleted) {
            return true;
        }
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            return attachToContentUi(a);
        }
        // Never block android_main waiting on main (NativeActivity lock inversion).
        // Post asynchronously; Rust retries on its normal cadence until attachCompleted.
        try {
            a.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    attachToContentUi(a);
                }
            });
        } catch (Throwable ignored) {
        }
        return attachCompleted;
    }

    private boolean attachToContentUi(Activity a) {
        try {
            if (a.getWindow() == null) {
                return false;
            }
            View root = a.getWindow().getDecorView();
            if (root == null) {
                return false;
            }
            ViewGroup content = root.findViewById(android.R.id.content);
            if (content == null) {
                return false;
            }
            if (getParent() == null) {
                content.addView(this, new FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            }
            if (!listenersRegistered && accessibilityManager != null) {
                try {
                    accessibilityManager.addAccessibilityStateChangeListener(this);
                    accessibilityManager.addTouchExplorationStateChangeListener(this);
                    listenersRegistered = true;
                } catch (Exception ignored) {
                    listenersRegistered = false;
                }
            }
            refreshAccessibilityFlags();
            attachCompleted = true;
            return true;
        } catch (Throwable t) {
            return false;
        }
    }

    public void detach() {
        final Activity a = activity;
        final AccessibilityManager am = accessibilityManager;
        final boolean hadListeners = listenersRegistered;
        listenersRegistered = false;
        actionQueue.clear();
        nodes = new A11ySnapshotCodec.Node[0];
        customLabels = new HashMap<Integer, String>();
        hoveredVirtualId = HOST_VIRTUAL_ID;
        accessibilityFocusedId = -1;
        this.activity = null;
        attachCompleted = false;
        if (a == null) {
            return;
        }
        Runnable r = new Runnable() {
            @Override
            public void run() {
                try {
                    if (hadListeners && am != null) {
                        try {
                            am.removeAccessibilityStateChangeListener(A11yOverlayView.this);
                        } catch (Exception ignored) {
                        }
                        try {
                            am.removeTouchExplorationStateChangeListener(A11yOverlayView.this);
                        } catch (Exception ignored) {
                        }
                    }
                    if (getParent() instanceof ViewGroup) {
                        ((ViewGroup) getParent()).removeView(A11yOverlayView.this);
                    }
                } catch (Throwable ignored) {
                }
            }
        };
        try {
            if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                r.run();
            } else {
                a.runOnUiThread(r);
            }
        } catch (Throwable ignored) {
        }
    }

    /** Decode and publish on the caller (Rust main) thread. Malformed JSON is ignored. */
    public void updateNodes(String json) {
        try {
            A11ySnapshotCodec.Node[] parsed = A11ySnapshotCodec.parse(json);
            boolean emptyBoth = parsed.length == 0 && nodes.length == 0;
            this.nodes = parsed;
            if (!emptyBoth && sAccessibilityEnabled) {
                Activity a = activity;
                if (a != null) {
                    try {
                        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
                            sendContainerChange();
                        } else {
                            a.runOnUiThread(new Runnable() {
                                @Override
                                public void run() {
                                    try {
                                        sendContainerChange();
                                    } catch (Throwable ignored) {
                                    }
                                }
                            });
                        }
                    } catch (Throwable ignored) {
                    }
                }
            }
        } catch (IllegalArgumentException ignored) {
            // Keep previous valid snapshot on bad input.
        }
    }

    /** entries are "<customActionId>\t<label>" lines built from Rust i18n. */
    public void setCustomActionLabels(String[] entries) {
        Map<Integer, String> map = new HashMap<Integer, String>();
        if (entries != null) {
            for (String entry : entries) {
                if (entry == null) {
                    continue;
                }
                int tab = entry.indexOf('\t');
                if (tab <= 0 || tab >= entry.length() - 1) {
                    continue;
                }
                try {
                    int id = Integer.parseInt(entry.substring(0, tab).trim());
                    if (id >= CUSTOM_ACTION_BASE) {
                        map.put(id, entry.substring(tab + 1));
                    }
                } catch (NumberFormatException ignored) {
                    // Skip invalid label id.
                }
            }
        }
        this.customLabels = map;
    }

    /** Non-blocking drain for Rust ui() loop. */
    public String[] pollActions() {
        List<String> out = new ArrayList<String>();
        String item;
        while ((item = actionQueue.poll()) != null) {
            out.add(item);
        }
        return out.toArray(new String[0]);
    }

    public void announce(String text) {
        if (text == null || text.length() == 0) {
            return;
        }
        final Activity a = activity;
        if (a == null || android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            try {
                announceForAccessibility(text);
            } catch (Throwable ignored) {
            }
            return;
        }
        final String value = text;
        try {
            a.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    try {
                        announceForAccessibility(value);
                    } catch (Throwable ignored) {
                    }
                }
            });
        } catch (Throwable ignored) {
        }
    }

    @Override
    public void onAccessibilityStateChanged(boolean enabled) {
        sAccessibilityEnabled = enabled;
        refreshAccessibilityFlags();
    }

    @Override
    public void onTouchExplorationStateChanged(boolean enabled) {
        sTouchExplorationEnabled = enabled;
    }

    private void refreshAccessibilityFlags() {
        if (accessibilityManager != null) {
            try {
                sAccessibilityEnabled = accessibilityManager.isEnabled();
                sTouchExplorationEnabled = accessibilityManager.isTouchExplorationEnabled();
            } catch (Exception ignored) {
                // Keep last known flags.
            }
        }
    }

    private void enqueueAction(String line) {
        if (actionQueue.size() < MAX_QUEUED_ACTIONS) {
            actionQueue.offer(line);
        }
    }

    private A11ySnapshotCodec.Node findById(int virtualId) {
        A11ySnapshotCodec.Node[] snapshot = nodes;
        for (A11ySnapshotCodec.Node n : snapshot) {
            if (n.id == virtualId) {
                return n;
            }
        }
        return null;
    }

    /**
     * Hit-test screen physical px coordinates. Among containing nodes, choose the
     * smallest area so small controls (buttons/chips) always beat background
     * containers (rows/sheets/canvas) regardless of id sort order.
     */
    private A11ySnapshotCodec.Node findBestNodeAt(float sx, float sy) {
        A11ySnapshotCodec.Node best = null;
        double bestArea = Double.MAX_VALUE;
        for (A11ySnapshotCodec.Node n : nodes) {
            if (n.r <= n.l || n.b <= n.t) {
                continue;
            }
            if (sx >= n.l && sx < n.r && sy >= n.t && sy < n.b) {
                double area = (double) (n.r - n.l) * (double) (n.b - n.t);
                if (area < bestArea || (area == bestArea && best != null && n.id < best.id)) {
                    bestArea = area;
                    best = n;
                }
            }
        }
        return best;
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        // Never intercept touch for normal pointer dispatch; TalkBack touch
        // exploration uses hover events instead. Remote touch isolation is
        // enforced in Rust android_input.rs (AInputQueue runs before Java Views).
        return false;
    }

    @Override
    public boolean dispatchHoverEvent(MotionEvent event) {
        if (!sAccessibilityEnabled) {
            return super.dispatchHoverEvent(event);
        }
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_HOVER_ENTER || action == MotionEvent.ACTION_HOVER_MOVE) {
            int[] loc = new int[2];
            getLocationOnScreen(loc);
            float sx = event.getX() + loc[0];
            float sy = event.getY() + loc[1];
            A11ySnapshotCodec.Node hit = findBestNodeAt(sx, sy);
            int hitId = hit != null ? hit.id : HOST_VIRTUAL_ID;
            if (hitId != hoveredVirtualId) {
                if (hoveredVirtualId != HOST_VIRTUAL_ID) {
                    sendVirtualEvent(hoveredVirtualId, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
                }
                hoveredVirtualId = hitId;
                if (hoveredVirtualId != HOST_VIRTUAL_ID) {
                    sendVirtualEvent(hoveredVirtualId, AccessibilityEvent.TYPE_VIEW_HOVER_ENTER);
                }
            }
            return true;
        } else if (action == MotionEvent.ACTION_HOVER_EXIT) {
            if (hoveredVirtualId != HOST_VIRTUAL_ID) {
                sendVirtualEvent(hoveredVirtualId, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT);
                hoveredVirtualId = HOST_VIRTUAL_ID;
            }
            return true;
        }
        return super.dispatchHoverEvent(event);
    }

    private void sendContainerChange() {
        ViewParent parent = getParent();
        if (parent == null) {
            return;
        }
        AccessibilityEvent ev = AccessibilityEvent.obtain(
                AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);
        ev.setSource(this);
        ev.setPackageName(getContext().getPackageName());
        ev.setContentChangeTypes(AccessibilityEvent.CONTENT_CHANGE_TYPE_SUBTREE);
        parent.requestSendAccessibilityEvent(this, ev);
    }

    private void sendVirtualEvent(int virtualId, int eventType) {
        ViewParent parent = getParent();
        if (parent == null || virtualId <= 0) {
            return;
        }
        A11ySnapshotCodec.Node n = findById(virtualId);
        AccessibilityEvent ev = AccessibilityEvent.obtain(eventType);
        ev.setSource(this, virtualId);
        ev.setPackageName(getContext().getPackageName());
        ev.setClassName(roleClassName(n != null ? n.role : "button"));
        if (n != null) {
            ev.setContentDescription(n.label);
            if (!n.password() && n.text.length() > 0) {
                ev.getText().add(n.text);
            }
            ev.setEnabled(n.enabled());
            if (n.chk >= 0) {
                ev.setChecked(n.chk == 1);
            }
        }
        parent.requestSendAccessibilityEvent(this, ev);
    }

    private static String roleClassName(String role) {
        if (role == null) {
            return "android.view.View";
        }
        switch (role) {
            case "button":
                return "android.widget.Button";
            case "edit":
                return "android.widget.EditText";
            case "toggle":
                return "android.widget.CompoundButton";
            case "check":
                return "android.widget.CheckBox";
            case "slider":
                return "android.widget.SeekBar";
            case "tab":
                return "android.widget.Button";
            case "link":
                return "android.widget.TextView";
            case "image":
                return "android.widget.ImageView";
            case "heading":
            case "text":
            default:
                return "android.widget.TextView";
        }
    }

    private AccessibilityNodeInfo buildNodeInfo(int virtualId) {
        if (virtualId == HOST_VIRTUAL_ID) {
            AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(this);
            Rect screen = new Rect();
            int[] loc = new int[2];
            getLocationOnScreen(loc);
            screen.set(loc[0], loc[1], loc[0] + Math.max(0, getWidth()), loc[1] + Math.max(0, getHeight()));
            info.setBoundsInScreen(screen);
            info.setClassName("android.view.View");
            info.setEnabled(true);
            info.setVisibleToUser(true);
            info.setImportantForAccessibility(true);
            return info;
        }
        A11ySnapshotCodec.Node n = findById(virtualId);
        if (n == null) {
            return null;
        }
        AccessibilityNodeInfo info = AccessibilityNodeInfo.obtain(this, virtualId);
        info.setSource(this, virtualId);
        info.setBoundsInScreen(new Rect(
                Math.round(n.l), Math.round(n.t), Math.round(n.r), Math.round(n.b)));
        int w = Math.max(0, Math.round(n.r - n.l));
        int h = Math.max(0, Math.round(n.b - n.t));
        info.setBoundsInParent(new Rect(0, 0, w, h));
        info.setClassName(roleClassName(n.role));
        info.setContentDescription(n.label);
        if (!n.password() && n.text.length() > 0) {
            info.setText(n.text);
        }
        info.setPassword(n.password());
        info.setEnabled(n.enabled());
        info.setSelected(n.selected());
        info.setVisibleToUser(true);
        info.setImportantForAccessibility(true);
        info.setFocusable(true);
        info.setAccessibilityFocused(accessibilityFocusedId == virtualId);
        if (n.chk >= 0) {
            info.setCheckable(true);
            info.setChecked(n.chk == 1);
        }
        info.setClickable(n.clickable() && n.enabled());

        if (n.enabled()) {
            info.addAction(FRAMEWORK_ACCESSIBILITY_FOCUS);
            info.addAction(FRAMEWORK_CLEAR_ACCESSIBILITY_FOCUS);
            if (n.clickable()) {
                info.addAction(FRAMEWORK_ACTION_CLICK);
                info.addAction(FRAMEWORK_ACTION_LONG_CLICK);
            }
            if ("edit".equals(n.role)) {
                info.addAction(FRAMEWORK_ACTION_SET_TEXT);
            }
        }
        Map<Integer, String> labels = customLabels;
        for (int actionId : n.act) {
            if (actionId >= CUSTOM_ACTION_BASE) {
                String label = labels.get(actionId);
                if (label != null) {
                    info.addAction(new AccessibilityNodeInfo.AccessibilityAction(actionId, label));
                } else {
                    info.addAction(actionId);
                }
            }
        }
        return info;
    }

    private boolean performNodeAction(int virtualId, int action, Bundle args) {
        if (virtualId == HOST_VIRTUAL_ID) {
            return false;
        }
        A11ySnapshotCodec.Node n = findById(virtualId);
        if (n == null) {
            return false;
        }
        if (action == FRAMEWORK_ACCESSIBILITY_FOCUS) {
            int previous = accessibilityFocusedId;
            if (previous != virtualId) {
                if (previous > 0) {
                    sendVirtualEvent(previous, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
                }
                accessibilityFocusedId = virtualId;
                sendVirtualEvent(virtualId, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED);
                enqueueAction("f\t" + virtualId);
            }
            return true;
        }
        if (action == FRAMEWORK_CLEAR_ACCESSIBILITY_FOCUS) {
            if (accessibilityFocusedId == virtualId) {
                accessibilityFocusedId = -1;
                sendVirtualEvent(virtualId, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED);
            }
            return true;
        }
        if (action == FRAMEWORK_ACTION_FOCUS) {
            return true;
        }
        if (!n.enabled()) {
            return false;
        }
        if (action == FRAMEWORK_ACTION_CLICK) {
            if (!n.clickable()) {
                return false;
            }
            enqueueAction("c\t" + virtualId);
            sendVirtualEvent(virtualId, AccessibilityEvent.TYPE_VIEW_CLICKED);
            return true;
        }
        if (action == FRAMEWORK_ACTION_LONG_CLICK) {
            if (!n.clickable()) {
                return false;
            }
            enqueueAction("lc\t" + virtualId);
            sendVirtualEvent(virtualId, AccessibilityEvent.TYPE_VIEW_LONG_CLICKED);
            return true;
        }
        if (action == FRAMEWORK_ACTION_SET_TEXT) {
            if (!"edit".equals(n.role)) {
                return false;
            }
            CharSequence value = args != null ? args.getCharSequence(ARG_SET_TEXT) : null;
            String s = value != null ? value.toString() : "";
            enqueueAction("t\t" + virtualId + "\t" + toHexUtf8(s));
            return true;
        }
        if (action >= CUSTOM_ACTION_BASE && n.hasAction(action)) {
            enqueueAction("a\t" + virtualId + "\t" + action);
            return true;
        }
        return false;
    }

    private static String toHexUtf8(String s) {
        byte[] bytes = s.getBytes(java.nio.charset.StandardCharsets.UTF_8);
        char[] hex = new char[bytes.length * 2];
        final char[] digits = "0123456789abcdef".toCharArray();
        for (int i = 0; i < bytes.length; i++) {
            int b = bytes[i] & 0xFF;
            hex[i * 2] = digits[b >> 4];
            hex[i * 2 + 1] = digits[b & 0x0F];
        }
        return new String(hex);
    }

    private List<AccessibilityNodeInfo> findNodesByText(String text) {
        List<AccessibilityNodeInfo> out = new ArrayList<AccessibilityNodeInfo>();
        if (text == null || text.length() == 0) {
            return out;
        }
        String needle = text.toLowerCase(java.util.Locale.ROOT);
        for (A11ySnapshotCodec.Node n : nodes) {
            String label = n.label.toLowerCase(java.util.Locale.ROOT);
            String val = n.password() ? "" : n.text.toLowerCase(java.util.Locale.ROOT);
            if (label.contains(needle) || val.contains(needle)) {
                AccessibilityNodeInfo info = buildNodeInfo(n.id);
                if (info != null) {
                    out.add(info);
                }
            }
        }
        return out;
    }

    private AccessibilityNodeInfo findFocusNode(int focus) {
        if (focus == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY && accessibilityFocusedId > 0) {
            return buildNodeInfo(accessibilityFocusedId);
        }
        return null;
    }

    private final class Provider extends AccessibilityNodeProvider {
        @Override
        public AccessibilityNodeInfo createAccessibilityNodeInfo(int virtualViewId) {
            return buildNodeInfo(virtualViewId);
        }

        @Override
        public boolean performAction(int virtualViewId, int action, Bundle arguments) {
            return performNodeAction(virtualViewId, action, arguments);
        }

        @Override
        public List<AccessibilityNodeInfo> findAccessibilityNodeInfosByText(
                String searched, int strategy) {
            return findNodesByText(searched);
        }

        @Override
        public AccessibilityNodeInfo findFocus(int focus) {
            return findFocusNode(focus);
        }
    }
}
