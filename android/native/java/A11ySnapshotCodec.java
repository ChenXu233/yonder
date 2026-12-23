package cool.cnb.yonder;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Pure-Java decoder for the compact node snapshot JSON emitted by Rust
 * `a11y_core::encode_nodes_json` (no Android imports, so it is unit-testable on
 * a host JVM). Produces immutable {@link Node} objects so `A11yOverlayView` can
 * swap one volatile array reference without locks and answer
 * AccessibilityNodeProvider queries with zero JNI or parsing on the main thread.
 *
 * Only throws {@link IllegalArgumentException} for malformed input (never
 * ArrayIndexOutOfBoundsException, NumberFormatException or StackOverflowError).
 */
final class A11ySnapshotCodec {
    static final int MAX_DEPTH = 32;
    static final int MAX_NODES = 2048;

    private A11ySnapshotCodec() {
    }

    static final class Node {
        public final int id;
        public final float l;
        public final float t;
        public final float r;
        public final float b;
        public final String role;
        public final int flags;
        public final int chk;
        public final String label;
        public final String text;
        public final int[] act;

        Node(int id, float l, float t, float r, float b, String role, int flags,
             int chk, String label, String text, int[] act) {
            this.id = id;
            this.l = l;
            this.t = t;
            this.r = r;
            this.b = b;
            this.role = role;
            this.flags = flags;
            this.chk = chk;
            this.label = label;
            this.text = text;
            this.act = act;
        }

        boolean enabled() {
            return (flags & 1) != 0;
        }

        boolean selected() {
            return (flags & 2) != 0;
        }

        boolean password() {
            return (flags & 4) != 0;
        }

        boolean clickable() {
            return (flags & 8) != 0;
        }

        boolean hasAction(int actionId) {
            for (int a : act) {
                if (a == actionId) {
                    return true;
                }
            }
            return false;
        }
    }

    static Node[] parse(String json) {
        if (json == null) {
            throw new IllegalArgumentException("null json");
        }
        try {
            Parser p = new Parser(json);
            p.skipWhitespace();
            Object root = p.readValue(0);
            p.skipWhitespace();
            if (p.pos != p.s.length()) {
                throw new IllegalArgumentException("trailing data at " + p.pos);
            }
            if (!(root instanceof List)) {
                throw new IllegalArgumentException("root must be array");
            }
            List<Object> list = (List<Object>) root;
            if (list.size() > MAX_NODES) {
                throw new IllegalArgumentException("too many nodes: " + list.size());
            }
            Node[] out = new Node[list.size()];
            for (int i = 0; i < list.size(); i++) {
                Object item = list.get(i);
                if (!(item instanceof Map)) {
                    throw new IllegalArgumentException("node " + i + " is not object");
                }
                Map<String, Object> m = (Map<String, Object>) item;
                int id = (int) requireInt(m.get("id"), "id");
                if (id <= 0) {
                    throw new IllegalArgumentException("non-positive node id " + id);
                }
                float l = requireFloat(m.get("l"), "l");
                float t = requireFloat(m.get("t"), "t");
                float r = requireFloat(m.get("r"), "r");
                float b = requireFloat(m.get("b"), "b");
                String role = requireString(m.get("role"), "role");
                int flags = (int) requireInt(m.get("flags"), "flags");
                int chk = (int) requireInt(m.get("chk"), "chk");
                String label = requireString(m.get("label"), "label");
                String text = requireString(m.get("text"), "text");
                Object actObj = m.get("act");
                if (!(actObj instanceof List)) {
                    throw new IllegalArgumentException("act must be array");
                }
                List<Object> actList = (List<Object>) actObj;
                int[] act = new int[actList.size()];
                for (int j = 0; j < actList.size(); j++) {
                    act[j] = (int) requireInt(actList.get(j), "act[" + j + "]");
                }
                // Defense-in-depth: password nodes never carry plaintext text.
                if ((flags & 4) != 0) {
                    text = "";
                }
                out[i] = new Node(id, l, t, r, b, role, flags, chk, label, text, act);
            }
            return out;
        } catch (IllegalArgumentException e) {
            throw e;
        } catch (RuntimeException e) {
            throw new IllegalArgumentException("malformed snapshot json", e);
        }
    }

    private static long requireInt(Object o, String name) {
        if (!(o instanceof String)) {
            throw new IllegalArgumentException(name + " must be number");
        }
        String s = (String) o;
        // Reject decimal points for integer fields.
        if (s.indexOf('.') >= 0 || s.indexOf('e') >= 0 || s.indexOf('E') >= 0) {
            throw new IllegalArgumentException(name + " not integer: " + s);
        }
        try {
            return Long.parseLong(s);
        } catch (NumberFormatException e) {
            throw new IllegalArgumentException("bad integer for " + name + ": " + s);
        }
    }

    private static float requireFloat(Object o, String name) {
        if (!(o instanceof String)) {
            throw new IllegalArgumentException(name + " must be number");
        }
        try {
            float v = Float.parseFloat((String) o);
            if (!Float.isFinite(v)) {
                throw new IllegalArgumentException(name + " not finite");
            }
            return v;
        } catch (NumberFormatException e) {
            throw new IllegalArgumentException("bad float for " + name);
        }
    }

    private static String requireString(Object o, String name) {
        if (!(o instanceof String)) {
            throw new IllegalArgumentException(name + " must be string");
        }
        return (String) o;
    }

    private static final class Parser {
        private final String s;
        private int pos;

        Parser(String s) {
            this.s = s;
        }

        void skipWhitespace() {
            int n = s.length();
            while (pos < n) {
                char c = s.charAt(pos);
                if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
                    pos++;
                } else {
                    break;
                }
            }
        }

        Object readValue(int depth) {
            if (depth > MAX_DEPTH) {
                throw new IllegalArgumentException("nesting too deep");
            }
            skipWhitespace();
            if (pos >= s.length()) {
                throw new IllegalArgumentException("unexpected end of json");
            }
            char c = s.charAt(pos);
            switch (c) {
                case '{':
                    return readObject(depth + 1);
                case '[':
                    return readArray(depth + 1);
                case '"':
                    return readString();
                case 't':
                    expectWord("true");
                    return Boolean.TRUE;
                case 'f':
                    expectWord("false");
                    return Boolean.FALSE;
                case 'n':
                    expectWord("null");
                    return null;
                default:
                    return readNumberToken();
            }
        }

        private Map<String, Object> readObject(int depth) {
            expectChar('{');
            Map<String, Object> map = new LinkedHashMap<String, Object>();
            skipWhitespace();
            if (peek() == '}') {
                pos++;
                return map;
            }
            while (true) {
                skipWhitespace();
                if (peek() != '"') {
                    throw new IllegalArgumentException("expected key string at " + pos);
                }
                String key = readString();
                skipWhitespace();
                expectChar(':');
                Object val = readValue(depth);
                map.put(key, val);
                skipWhitespace();
                char next = peek();
                if (next == ',') {
                    pos++;
                } else if (next == '}') {
                    pos++;
                    return map;
                } else {
                    throw new IllegalArgumentException("expected , or } at " + pos);
                }
            }
        }

        private List<Object> readArray(int depth) {
            expectChar('[');
            List<Object> list = new ArrayList<Object>();
            skipWhitespace();
            if (peek() == ']') {
                pos++;
                return list;
            }
            while (true) {
                Object val = readValue(depth);
                list.add(val);
                skipWhitespace();
                char next = peek();
                if (next == ',') {
                    pos++;
                } else if (next == ']') {
                    pos++;
                    return list;
                } else {
                    throw new IllegalArgumentException("expected , or ] at " + pos);
                }
            }
        }

        private char peek() {
            if (pos >= s.length()) {
                throw new IllegalArgumentException("unexpected end of json");
            }
            return s.charAt(pos);
        }

        private void expectChar(char c) {
            if (pos >= s.length() || s.charAt(pos) != c) {
                throw new IllegalArgumentException("expected '" + c + "' at " + pos);
            }
            pos++;
        }

        private void expectWord(String word) {
            if (!s.startsWith(word, pos)) {
                throw new IllegalArgumentException("expected " + word + " at " + pos);
            }
            pos += word.length();
        }

        private String readNumberToken() {
            int start = pos;
            int n = s.length();
            if (pos < n && s.charAt(pos) == '-') {
                pos++;
            }
            int digitsStart = pos;
            while (pos < n && s.charAt(pos) >= '0' && s.charAt(pos) <= '9') {
                pos++;
            }
            if (pos == digitsStart) {
                throw new IllegalArgumentException("invalid value at " + start);
            }
            if (s.charAt(digitsStart) == '0' && pos - digitsStart > 1) {
                throw new IllegalArgumentException("leading zero number at " + start);
            }
            if (pos < n && s.charAt(pos) == '.') {
                pos++;
                int fracStart = pos;
                while (pos < n && s.charAt(pos) >= '0' && s.charAt(pos) <= '9') {
                    pos++;
                }
                if (pos == fracStart) {
                    throw new IllegalArgumentException("empty fraction at " + start);
                }
            }
            if (pos < n && (s.charAt(pos) == 'e' || s.charAt(pos) == 'E')) {
                pos++;
                if (pos < n && (s.charAt(pos) == '+' || s.charAt(pos) == '-')) {
                    pos++;
                }
                int expStart = pos;
                while (pos < n && s.charAt(pos) >= '0' && s.charAt(pos) <= '9') {
                    pos++;
                }
                if (pos == expStart) {
                    throw new IllegalArgumentException("empty exponent at " + start);
                }
            }
            return s.substring(start, pos);
        }

        private String readString() {
            expectChar('"');
            StringBuilder sb = new StringBuilder();
            int n = s.length();
            while (pos < n) {
                char c = s.charAt(pos++);
                if (c == '"') {
                    return sb.toString();
                }
                if (c < 0x20) {
                    throw new IllegalArgumentException("unescaped control char in string");
                }
                if (c != '\\') {
                    if (Character.isHighSurrogate(c)) {
                        if (pos < n && Character.isLowSurrogate(s.charAt(pos))) {
                            sb.append(c).append(s.charAt(pos++));
                        } else {
                            throw new IllegalArgumentException("unpaired high surrogate");
                        }
                    } else if (Character.isLowSurrogate(c)) {
                        throw new IllegalArgumentException("unpaired low surrogate");
                    } else {
                        sb.append(c);
                    }
                    continue;
                }
                if (pos >= n) {
                    throw new IllegalArgumentException("unterminated escape");
                }
                char esc = s.charAt(pos++);
                switch (esc) {
                    case '"':
                        sb.append('"');
                        break;
                    case '\\':
                        sb.append('\\');
                        break;
                    case '/':
                        sb.append('/');
                        break;
                    case 'b':
                        sb.append('\b');
                        break;
                    case 'f':
                        sb.append('\f');
                        break;
                    case 'n':
                        sb.append('\n');
                        break;
                    case 'r':
                        sb.append('\r');
                        break;
                    case 't':
                        sb.append('\t');
                        break;
                    case 'u': {
                        int unit = readHex4();
                        char u = (char) unit;
                        if (Character.isHighSurrogate(u)) {
                            // Require \uDC00-\uDFFF next.
                            if (pos + 1 >= n || s.charAt(pos) != '\\' || s.charAt(pos + 1) != 'u') {
                                throw new IllegalArgumentException("missing low surrogate escape");
                            }
                            pos += 2;
                            int low = readHex4();
                            if (!Character.isLowSurrogate((char) low)) {
                                throw new IllegalArgumentException("invalid low surrogate");
                            }
                            sb.appendCodePoint(Character.toCodePoint(u, (char) low));
                        } else if (Character.isLowSurrogate(u)) {
                            throw new IllegalArgumentException("unexpected low surrogate");
                        } else {
                            sb.append(u);
                        }
                        break;
                    }
                    default:
                        throw new IllegalArgumentException("unknown escape \\" + esc);
                }
            }
            throw new IllegalArgumentException("unterminated string");
        }

        private int readHex4() {
            if (pos + 4 > s.length()) {
                throw new IllegalArgumentException("short unicode escape");
            }
            int v = 0;
            for (int i = 0; i < 4; i++) {
                char c = s.charAt(pos++);
                int d = Character.digit(c, 16);
                if (d < 0) {
                    throw new IllegalArgumentException("bad hex digit");
                }
                v = (v << 4) | d;
            }
            return v;
        }
    }
}
