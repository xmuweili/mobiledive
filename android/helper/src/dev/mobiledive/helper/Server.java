package dev.mobiledive.helper;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Instrumentation;
import android.app.UiAutomation;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Rect;
import android.os.Bundle;
import android.os.SystemClock;
import android.util.Log;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import org.json.JSONObject;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.TimeoutException;

/**
 * Long-running instrumentation started with
 * {@code am instrument -e port 7911 dev.mobiledive.helper/.Server}.
 *
 * <p>HTTP endpoints on 127.0.0.1:port (reach them with {@code adb forward}):
 * <ul>
 *   <li>GET  /status                       {"ok":true,"version":1}</li>
 *   <li>GET  /screenshot                   JPEG of the current screen</li>
 *   <li>GET  /hierarchy?idle=ms            uiautomator-style XML; waits up to ms for the UI to settle</li>
 *   <li>POST /tap        {"x","y"}</li>
 *   <li>POST /longpress  {"x","y","ms"}</li>
 *   <li>POST /swipe      {"x1","y1","x2","y2","ms"}</li>
 *   <li>POST /key        {"code"}           Android key code</li>
 *   <li>POST /text       {"text"}           appends to the focused text field; 409 if none</li>
 *   <li>POST /quit</li>
 * </ul>
 */
public class Server extends Instrumentation {
    private static final String TAG = "mobiledive";
    static final int VERSION = 1;

    private UiAutomation ui;
    private int port = 7911;
    private volatile boolean running = true;

    @Override
    public void onCreate(Bundle args) {
        super.onCreate(args);
        if (args != null && args.getString("port") != null) {
            port = Integer.parseInt(args.getString("port"));
        }
        start();
    }

    @Override
    public void onStart() {
        ui = getUiAutomation(UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
        AccessibilityServiceInfo info = ui.getServiceInfo();
        info.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                | AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
                | AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS;
        ui.setServiceInfo(info);
        try (ServerSocket server = new ServerSocket(port, 16, InetAddress.getByName("127.0.0.1"))) {
            Log.i(TAG, "listening on 127.0.0.1:" + port);
            while (running) {
                final Socket s = server.accept();
                Thread t = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        handle(s);
                    }
                }, "mobiledive-conn");
                t.setDaemon(true);
                t.start();
            }
        } catch (IOException e) {
            Log.e(TAG, "server stopped", e);
        }
        finish(0, new Bundle());
    }

    // ---- HTTP ---------------------------------------------------------------

    private void handle(Socket s) {
        try (Socket sock = s) {
            InputStream in = new BufferedInputStream(sock.getInputStream());
            String requestLine = readLine(in);
            if (requestLine == null) return;
            Map<String, String> headers = new HashMap<>();
            String line;
            while ((line = readLine(in)) != null && !line.isEmpty()) {
                int c = line.indexOf(':');
                if (c > 0) headers.put(line.substring(0, c).trim().toLowerCase(Locale.ROOT), line.substring(c + 1).trim());
            }
            int len = headers.containsKey("content-length") ? Integer.parseInt(headers.get("content-length")) : 0;
            byte[] body = new byte[len];
            int read = 0;
            while (read < len) {
                int n = in.read(body, read, len - read);
                if (n < 0) break;
                read += n;
            }
            String[] parts = requestLine.split(" ");
            String method = parts[0];
            String target = parts.length > 1 ? parts[1] : "/";
            String path = target;
            Map<String, String> query = new HashMap<>();
            int q = target.indexOf('?');
            if (q >= 0) {
                path = target.substring(0, q);
                for (String kv : target.substring(q + 1).split("&")) {
                    int e = kv.indexOf('=');
                    if (e > 0) query.put(kv.substring(0, e), kv.substring(e + 1));
                }
            }
            Response r;
            try {
                r = route(method, path, query, new String(body, StandardCharsets.UTF_8));
            } catch (Exception e) {
                Log.e(TAG, "request failed: " + requestLine, e);
                r = Response.json(500, error(e.toString()));
            }
            OutputStream out = sock.getOutputStream();
            String head = "HTTP/1.1 " + r.status + " " + (r.status < 300 ? "OK" : "Error") + "\r\n"
                    + "Content-Type: " + r.type + "\r\n"
                    + "Content-Length: " + r.body.length + "\r\n"
                    + "Connection: close\r\n\r\n";
            out.write(head.getBytes(StandardCharsets.US_ASCII));
            out.write(r.body);
            out.flush();
        } catch (IOException e) {
            Log.w(TAG, "connection error", e);
        }
    }

    private static String readLine(InputStream in) throws IOException {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        int c;
        while ((c = in.read()) >= 0) {
            if (c == '\n') break;
            if (c != '\r') b.write(c);
        }
        if (c < 0 && b.size() == 0) return null;
        return b.toString("UTF-8");
    }

    private Response route(String method, String path, Map<String, String> query, String body) throws Exception {
        switch (method + " " + path) {
            case "GET /status": {
                JSONObject o = new JSONObject();
                o.put("ok", true);
                o.put("version", VERSION);
                return Response.json(200, o);
            }
            case "GET /screenshot":
                return screenshot();
            case "GET /hierarchy": {
                long idle = query.containsKey("idle") ? Long.parseLong(query.get("idle")) : 0;
                if (idle > 0) waitIdle(idle);
                return new Response(200, "application/xml; charset=utf-8", hierarchy().getBytes(StandardCharsets.UTF_8));
            }
            case "POST /tap": {
                JSONObject a = new JSONObject(body);
                float x = (float) a.getDouble("x"), y = (float) a.getDouble("y");
                touch(x, y, x, y, 50);
                return ok();
            }
            case "POST /longpress": {
                JSONObject a = new JSONObject(body);
                float x = (float) a.getDouble("x"), y = (float) a.getDouble("y");
                touch(x, y, x, y, a.optLong("ms", 800));
                return ok();
            }
            case "POST /swipe": {
                JSONObject a = new JSONObject(body);
                touch((float) a.getDouble("x1"), (float) a.getDouble("y1"),
                        (float) a.getDouble("x2"), (float) a.getDouble("y2"), a.optLong("ms", 300));
                return ok();
            }
            case "POST /key":
                key(new JSONObject(body).getInt("code"));
                return ok();
            case "POST /text":
                return text(new JSONObject(body).getString("text"));
            case "POST /quit":
                running = false;
                return ok();
            default:
                return Response.json(404, error("no route " + method + " " + path));
        }
    }

    // ---- Screen -------------------------------------------------------------

    private Response screenshot() {
        Bitmap bmp = ui.takeScreenshot();
        if (bmp == null) return Response.json(503, error("screenshot unavailable"));
        if (bmp.getConfig() == Bitmap.Config.HARDWARE) {
            Bitmap copy = bmp.copy(Bitmap.Config.ARGB_8888, false);
            bmp.recycle();
            bmp = copy;
        }
        ByteArrayOutputStream out = new ByteArrayOutputStream(512 * 1024);
        bmp.compress(Bitmap.CompressFormat.JPEG, 90, out);
        bmp.recycle();
        return new Response(200, "image/jpeg", out.toByteArray());
    }

    private void waitIdle(long timeoutMs) {
        try {
            ui.waitForIdle(150, timeoutMs);
        } catch (TimeoutException ignored) {
            // A screen that never settles (animations, counters): use it as it is.
        }
    }

    private String hierarchy() {
        StringBuilder sb = new StringBuilder(64 * 1024);
        sb.append("<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation=\"")
                .append(rotation()).append("\">");
        List<AccessibilityNodeInfo> roots = new ArrayList<>();
        AccessibilityNodeInfo active = ui.getRootInActiveWindow();
        if (active != null) roots.add(active);
        // Other windows that can matter: the keyboard and system dialogs.
        for (AccessibilityWindowInfo w : ui.getWindows()) {
            int type = w.getType();
            if (type != AccessibilityWindowInfo.TYPE_INPUT_METHOD && type != AccessibilityWindowInfo.TYPE_SYSTEM) continue;
            AccessibilityNodeInfo r = w.getRoot();
            if (r == null) continue;
            if (active != null && r.equals(active)) continue;
            CharSequence pkg = r.getPackageName();
            // Skip the status and navigation bars, keep system dialogs.
            if (type == AccessibilityWindowInfo.TYPE_SYSTEM && !w.isFocused() && pkg != null
                    && "com.android.systemui".contentEquals(pkg)) continue;
            roots.add(r);
        }
        for (int i = 0; i < roots.size(); i++) node(sb, roots.get(i), i, 0);
        sb.append("</hierarchy>");
        return sb.toString();
    }

    private void node(StringBuilder sb, AccessibilityNodeInfo n, int index, int depth) {
        if (n == null || depth > 60) return;
        if (!n.isVisibleToUser()) return;
        Rect r = new Rect();
        n.getBoundsInScreen(r);
        sb.append("<node index=\"").append(index).append('"');
        attr(sb, "text", n.getText());
        attr(sb, "resource-id", n.getViewIdResourceName());
        attr(sb, "class", n.getClassName());
        attr(sb, "package", n.getPackageName());
        attr(sb, "content-desc", n.getContentDescription());
        attr(sb, "hint", n.getHintText());
        bool(sb, "checkable", n.isCheckable());
        bool(sb, "checked", n.isChecked());
        bool(sb, "clickable", n.isClickable());
        bool(sb, "enabled", n.isEnabled());
        bool(sb, "focusable", n.isFocusable());
        bool(sb, "focused", n.isFocused());
        bool(sb, "scrollable", n.isScrollable());
        bool(sb, "long-clickable", n.isLongClickable());
        bool(sb, "password", n.isPassword());
        bool(sb, "selected", n.isSelected());
        sb.append(" bounds=\"[").append(r.left).append(',').append(r.top).append("][")
                .append(r.right).append(',').append(r.bottom).append("]\">");
        for (int i = 0; i < n.getChildCount(); i++) node(sb, n.getChild(i), i, depth + 1);
        sb.append("</node>");
    }

    private static void attr(StringBuilder sb, String name, CharSequence value) {
        sb.append(' ').append(name).append("=\"");
        if (value != null) {
            for (int i = 0; i < value.length(); i++) {
                char c = value.charAt(i);
                switch (c) {
                    case '&': sb.append("&amp;"); break;
                    case '<': sb.append("&lt;"); break;
                    case '>': sb.append("&gt;"); break;
                    case '"': sb.append("&quot;"); break;
                    case '\n': sb.append("&#10;"); break;
                    default:
                        if (c >= 0x20 || c == '\t') sb.append(c);
                }
            }
        }
        sb.append('"');
    }

    private static void bool(StringBuilder sb, String name, boolean v) {
        sb.append(' ').append(name).append("=\"").append(v).append('"');
    }

    @SuppressWarnings("deprecation")
    private int rotation() {
        WindowManager wm = (WindowManager) getContext().getSystemService(Context.WINDOW_SERVICE);
        return wm.getDefaultDisplay().getRotation();
    }

    // ---- Input --------------------------------------------------------------

    private void touch(float x1, float y1, float x2, float y2, long ms) throws InterruptedException {
        long down = SystemClock.uptimeMillis();
        inject(MotionEvent.obtain(down, down, MotionEvent.ACTION_DOWN, x1, y1, 0));
        int steps = (x1 == x2 && y1 == y2) ? 0 : (int) Math.max(5, ms / 10);
        for (int i = 1; i <= steps; i++) {
            Thread.sleep(Math.max(1, ms / steps));
            float f = (float) i / steps;
            inject(MotionEvent.obtain(down, SystemClock.uptimeMillis(), MotionEvent.ACTION_MOVE,
                    x1 + (x2 - x1) * f, y1 + (y2 - y1) * f, 0));
        }
        if (steps == 0) Thread.sleep(ms);
        inject(MotionEvent.obtain(down, SystemClock.uptimeMillis(), MotionEvent.ACTION_UP, x2, y2, 0));
    }

    private void inject(MotionEvent e) {
        e.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        ui.injectInputEvent(e, true);
        e.recycle();
    }

    private void key(int code) {
        long now = SystemClock.uptimeMillis();
        ui.injectInputEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, code, 0, 0,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD), true);
        ui.injectInputEvent(new KeyEvent(now, SystemClock.uptimeMillis(), KeyEvent.ACTION_UP, code, 0, 0,
                KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, InputDevice.SOURCE_KEYBOARD), true);
    }

    /** Appends to the focused text field. Works for any language, unlike `input text`. */
    private Response text(String text) {
        AccessibilityNodeInfo f = ui.findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
        if (f == null || !f.isEditable()) return Response.json(409, error("no focused text field"));
        if (f.isPassword()) return Response.json(403, error("refusing to type into a password field"));
        CharSequence cur = f.isShowingHintText() ? null : f.getText();
        String next = (cur == null ? "" : cur.toString()) + text;
        Bundle args = new Bundle();
        args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, next);
        if (!f.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
            return Response.json(409, error("the text field did not accept the text"));
        }
        Bundle sel = new Bundle();
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, next.length());
        sel.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, next.length());
        f.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel);
        return ok();
    }

    // ---- Helpers ------------------------------------------------------------

    private static Response ok() {
        try {
            return Response.json(200, new JSONObject().put("ok", true));
        } catch (Exception e) {
            throw new RuntimeException(e);
        }
    }

    private static JSONObject error(String msg) {
        try {
            return new JSONObject().put("ok", false).put("error", msg);
        } catch (Exception e) {
            throw new RuntimeException(e);
        }
    }

    static final class Response {
        final int status;
        final String type;
        final byte[] body;

        Response(int status, String type, byte[] body) {
            this.status = status;
            this.type = type;
            this.body = body;
        }

        static Response json(int status, JSONObject o) {
            return new Response(status, "application/json", o.toString().getBytes(StandardCharsets.UTF_8));
        }
    }
}
