import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.MotionEvent;
import java.lang.reflect.Method;

public final class AndroidTouchMotion {
    private static final int TICK_MS = 8;
    private static final int TAP_MS = 60;
    private static final float TOUCH_SIZE = 0.05f;
    private static final double PAN_TURNS_PER_SECOND = 0.5;
    private static final float DRAG_SWEEPS_PER_SECOND = 2;

    private final Object input;
    private final Method inject;

    static Class<?> inputManager() throws ClassNotFoundException {
        try {
            return Class.forName("android.hardware.input.InputManagerGlobal");
        } catch (ClassNotFoundException beforeAndroid14) {
            return Class.forName("android.hardware.input.InputManager");
        }
    }

    private AndroidTouchMotion() throws Exception {
        Class<?> manager = inputManager();
        input = manager.getMethod("getInstance").invoke(null);
        inject = manager.getMethod("injectInputEvent", InputEvent.class, int.class);
    }

    private void send(long down, int action, float[][] points) throws Exception {
        MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[points.length];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[points.length];
        for (int i = 0; i < points.length; i++) {
            properties[i] = new MotionEvent.PointerProperties();
            properties[i].id = i;
            properties[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = points[i][0];
            coords[i].y = points[i][1];
            coords[i].pressure = 1;
            coords[i].size = TOUCH_SIZE;
        }
        MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, points.length, properties, coords,
            0, 0, 1, 1, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        try {
            if (!((Boolean) inject.invoke(input, event, 0))) throw new IllegalStateException("Injection failed");
        } finally {
            event.recycle();
        }
    }

    private static void mark(String name) {
        System.out.println(name + " " + SystemClock.elapsedRealtimeNanos());
    }

    private void tap(float x, float y) throws Exception {
        long down = SystemClock.uptimeMillis();
        float[][] at = {{x, y}};
        mark("tap_start");
        send(down, MotionEvent.ACTION_DOWN, at);
        SystemClock.sleep(TAP_MS);
        send(down, MotionEvent.ACTION_UP, at);
        mark("tap_end");
    }

    private void swipe(float x0, float y0, float x1, float y1, int millis) throws Exception {
        long down = SystemClock.uptimeMillis();
        mark("swipe_start");
        send(down, MotionEvent.ACTION_DOWN, new float[][] {{x0, y0}});
        int steps = Math.max(1, millis / TICK_MS);
        for (int i = 1; i <= steps; i++) {
            SystemClock.sleep(TICK_MS);
            float t = i / (float) steps;
            send(down, MotionEvent.ACTION_MOVE, new float[][] {{x0 + (x1 - x0) * t, y0 + (y1 - y0) * t}});
        }
        send(down, MotionEvent.ACTION_UP, new float[][] {{x1, y1}});
        mark("swipe_end");
    }

    private void drag(float x0, float y0, float x1, float y1, int seconds) throws Exception {
        long down = SystemClock.uptimeMillis();
        send(down, MotionEvent.ACTION_DOWN, new float[][] {{x0, y0}});
        mark("drag_start");
        for (int tick = 1; tick <= seconds * 1000 / TICK_MS; tick++) {
            long delay = down + (long) tick * TICK_MS - SystemClock.uptimeMillis();
            if (delay > 0) SystemClock.sleep(delay);
            float t = 1 - Math.abs(1 - (SystemClock.uptimeMillis() - down) / 1000f * DRAG_SWEEPS_PER_SECOND % 2);
            send(down, MotionEvent.ACTION_MOVE, new float[][] {{x0 + (x1 - x0) * t, y0 + (y1 - y0) * t}});
        }
        mark("drag_end");
        send(down, MotionEvent.ACTION_UP, new float[][] {{x0, y0}});
    }

    private void pan(float cx, float cy, float gap, float reach, int seconds) throws Exception {
        long down = SystemClock.uptimeMillis();
        float[][] points = {{cx - gap, cy}, {cx + gap, cy}};
        send(down, MotionEvent.ACTION_DOWN, new float[][] {points[0]});
        send(down, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), points);
        mark("pan_start");
        long start = SystemClock.uptimeMillis();
        for (int tick = 1; tick <= seconds * 1000 / TICK_MS; tick++) {
            long delay = start + (long) tick * TICK_MS - SystemClock.uptimeMillis();
            if (delay > 0) SystemClock.sleep(delay);
            double phase = (SystemClock.uptimeMillis() - start) / 1000.0 * 2 * Math.PI * PAN_TURNS_PER_SECOND;
            float dx = (float) (reach * Math.sin(phase));
            float dy = (float) (reach * 0.5 * Math.sin(phase * 2));
            points = new float[][] {{cx - gap + dx, cy + dy}, {cx + gap + dx, cy + dy}};
            send(down, MotionEvent.ACTION_MOVE, points);
        }
        mark("pan_end");
        send(down, MotionEvent.ACTION_POINTER_UP | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), points);
        send(down, MotionEvent.ACTION_UP, new float[][] {points[0]});
    }

    public static void main(String[] args) throws Exception {
        AndroidTouchMotion touch = new AndroidTouchMotion();
        switch (args[0]) {
            case "tap": touch.tap(Float.parseFloat(args[1]), Float.parseFloat(args[2])); break;
            case "swipe": touch.swipe(Float.parseFloat(args[1]), Float.parseFloat(args[2]), Float.parseFloat(args[3]),
                Float.parseFloat(args[4]), Integer.parseInt(args[5])); break;
            case "drag": touch.drag(Float.parseFloat(args[1]), Float.parseFloat(args[2]), Float.parseFloat(args[3]),
                Float.parseFloat(args[4]), Integer.parseInt(args[5])); break;
            case "pan": touch.pan(Float.parseFloat(args[1]), Float.parseFloat(args[2]), Float.parseFloat(args[3]),
                Float.parseFloat(args[4]), Integer.parseInt(args[5])); break;
            default: throw new IllegalArgumentException("tap x y | swipe x0 y0 x1 y1 ms | drag x0 y0 x1 y1 seconds | pan cx cy gap reach seconds");
        }
    }
}
