package io.github.therealsamyak.serverstatusdisplay;

import android.app.*;
import android.appwidget.AppWidgetManager;
import android.content.ComponentName;
import android.content.Intent;
import android.hardware.display.*;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.RemoteViews;
import android.widget.TextView;
import android.graphics.PixelFormat;
import android.media.Image;
import android.media.ImageReader;
import android.os.Bundle;
import android.view.MotionEvent;
import android.os.SystemClock;
import java.io.File;
import java.io.FileOutputStream;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.FutureTask;
import java.util.function.Consumer;
import java.util.function.Predicate;

// App-owned virtual display only. Never mirror a device display or inject system input.
public final class Offscreen extends Instrumentation {
    private static final int WIDTH = 810, HEIGHT = 1755;
    private static final int ACCENT = 0xff92e4ff;
    private VirtualDisplay display;
    private Activity activity;
    private ImageReader reader;
    private volatile Bitmap last;
    private volatile int frames;
    private Bitmap previous;

    private void verifyState(String name, String mode) throws Exception {
        File file = new File(getTargetContext().getFilesDir(), "display");
        String actual = new String(Files.readAllBytes(file.toPath()), java.nio.charset.StandardCharsets.UTF_8);
        if (!actual.equals(name + "\n" + mode)) throw new IllegalStateException("Unexpected saved preferences");
    }

    @Override public void onCreate(Bundle args) { super.onCreate(args); start(); }

    private void readFrame(ImageReader source) {
        try (Image image = source.acquireLatestImage()) {
            if (image == null) return;
            Image.Plane plane = image.getPlanes()[0];
            Bitmap next = Bitmap.createBitmap(plane.getRowStride() / plane.getPixelStride(),
                HEIGHT, Bitmap.Config.ARGB_8888);
            next.copyPixelsFromBuffer(plane.getBuffer());
            last = Bitmap.createBitmap(next, 0, 0, WIDTH, HEIGHT);
            frames++;
        }
    }

    private Bitmap waitForFrame(String state, Predicate<Bitmap> shows) {
        long end = SystemClock.uptimeMillis() + 8000;
        while (true) {
            Bitmap frame = last;
            if (frame != null && shows.test(frame)) return frame;
            if (SystemClock.uptimeMillis() > end) throw new IllegalStateException("No frame showing " + state);
            SystemClock.sleep(100);
        }
    }

    // Saves the same frame that passed the check.
    private void capture(String name, Predicate<Bitmap> shows) throws Exception {
        SystemClock.sleep(1500); // Let wallpaper decodes finish.
        previous = waitForFrame(name, frame -> !frame.sameAs(previous) && shows.test(frame));
        savePng(name, previous);
    }

    private void savePng(String name, Bitmap image) throws Exception {
        try (FileOutputStream out = new FileOutputStream(new File(getTargetContext().getCacheDir(), name + ".png"))) {
            if (!image.compress(Bitmap.CompressFormat.PNG, 100, out))
                throw new IllegalStateException("Could not save " + name);
        }
    }

    // The fixed board header replaces the wallpaper.
    private static boolean board(Bitmap frame) {
        return frame.getPixel(20, 90) == 0xff0d1828;
    }

    // The lavender cache meter is below the fold on this 810 × 1755 test surface.
    private static boolean boardScrolled(Bitmap frame) {
        for (int y = HEIGHT - 250; y < HEIGHT; y++) {
            // x=500 is inside the 68% cache fill but beyond the 62% storage fill.
            if (frame.getPixel(220, y) == 0xffc5b3ff && frame.getPixel(500, y) == 0xffc5b3ff) return true;
        }
        return false;
    }

    // Left edge of the selected gallery card's accent border, or -1 outside the
    // gallery. No other screen draws a vertical accent line this tall.
    private static int selectedCard(Bitmap frame) {
        int[] column = new int[HEIGHT];
        for (int x = 0; x < WIDTH; x++) {
            frame.getPixels(column, 0, 1, x, 0, 1, HEIGHT);
            if (hasAccentRun(column, 200)) return x;
        }
        return -1;
    }

    // Home has the phone card's accent memory meter and neither other screen.
    private static boolean home(Bitmap frame) {
        if (board(frame) || selectedCard(frame) >= 0) return false;
        int[] row = new int[WIDTH];
        for (int y = HEIGHT / 2; y < HEIGHT; y++) {
            frame.getPixels(row, 0, WIDTH, 0, y, WIDTH, 1);
            if (hasAccentRun(row, 100)) return true;
        }
        return false;
    }

    private static boolean hasAccentRun(int[] pixels, int length) {
        int run = 0;
        for (int pixel : pixels) {
            run = pixel == ACCENT ? run + 1 : 0;
            if (run == length) return true;
        }
        return false;
    }

    private void tap(float x, float y) {
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN, x, y);
        SystemClock.sleep(80);
        touch(down, MotionEvent.ACTION_UP, x, y);
        SystemClock.sleep(80);
    }

    private void swipeUp(float x, float start, float end) {
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN, x, start);
        for (int step = 1; step <= 10; step++) {
            SystemClock.sleep(32);
            touch(down, MotionEvent.ACTION_MOVE, x, start + (end - start) * step / 10);
        }
        touch(down, MotionEvent.ACTION_UP, x, end);
    }

    private void touch(long down, int action, float x, float y) {
        runOnMainSync(() -> {
            MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0);
            activity.dispatchTouchEvent(event);
            event.recycle();
        });
    }

    private void renderWidget(String name, RemoteViews views, int width, int height, Consumer<View> check)
            throws Exception {
        Bitmap image = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
        FutureTask<Void> render = new FutureTask<>(() -> {
            View card = views.apply(activity, new FrameLayout(activity));
            activity.addContentView(card, new FrameLayout.LayoutParams(image.getWidth(), image.getHeight()));
            try {
                card.measure(View.MeasureSpec.makeMeasureSpec(image.getWidth(), View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(image.getHeight(), View.MeasureSpec.EXACTLY));
                card.layout(0, 0, image.getWidth(), image.getHeight());
                check.accept(card);
                card.draw(new Canvas(image));
            } finally {
                ((android.view.ViewGroup) card.getParent()).removeView(card);
            }
        }, null);
        runOnMainSync(render);
        render.get(); // A failed check reaches onStart's catch instead of the main thread.
        savePng(name, image);
    }

    private void checkProvider(Class<?> receiver) {
        ComponentName component = new ComponentName(activity, receiver);
        boolean found = AppWidgetManager.getInstance(activity)
            .getInstalledProvidersForPackage(activity.getPackageName(), android.os.Process.myUserHandle())
            .stream().anyMatch(provider -> component.equals(provider.provider));
        if (!found) throw new IllegalStateException("Widget picker entry missing for " + component);
    }

    private static void checkText(View parent, int id, String expected) {
        TextView view = parent.findViewById(id);
        if (!expected.contentEquals(view.getText())
            || view.getBottom() > ((View) view.getParent()).getHeight()
            || view.getTop() < 0 || view.getLayout().getHeight() > view.getHeight()
            || view.getLayout().getLineEnd(view.getLineCount() - 1) != expected.length())
            throw new IllegalStateException("Missing or clipped widget text: " + expected);
    }

    private void checkServerWidget(String name, ServerWidget receiver,
            String title, String value, String caption, int progress, String[] labels, String[] metrics)
            throws Exception {
        checkProvider(receiver.getClass());
        renderWidget(name, receiver.snapshot(activity), 576, 420, card -> {
            checkText(card, R.id.server_title, title);
            checkText(card, R.id.server_demo, "Demo data");
            checkText(card, R.id.server_value, value);
            checkText(card, R.id.server_caption, caption);
            ProgressBar meter = card.findViewById(R.id.server_meter);
            LinearLayout details = card.findViewById(R.id.server_details);
            if (!card.isClickable() || meter.getProgress() != progress
                || details.getChildCount() != labels.length || details.getBottom() > card.getHeight())
                throw new IllegalStateException("Missing action, meter or details in " + name);
            for (int index = 0; index < labels.length; index++) {
                View row = details.getChildAt(index);
                checkText(row, R.id.detail_name, labels[index]);
                checkText(row, R.id.detail_value, metrics[index]);
            }
        });
    }

    private void checkWidgets() throws Exception {
        checkProvider(StatusWidget.class);
        renderWidget("widget-phone", StatusWidget.snapshot(activity), 720, 270, card -> {
            TextView usage = card.findViewById(R.id.usage);
            if (!usage.getText().toString().contains("Storage") || !card.findViewById(R.id.refresh).isClickable())
                throw new IllegalStateException("Missing widget data or refresh action");
            TextView clock = card.findViewById(R.id.clock);
            clock.onVisibilityAggregated(true);
            if (clock.getText().length() == 0) throw new IllegalStateException("Missing clock");
        });
        checkServerWidget("widget-overview", new ServerWidget.Overview(),
            "Server overview", "5/6", "hosts online", 83,
            new String[] {"Containers running", "Agent tokens today", "Services healthy"},
            new String[] {"18/20", "1.84M", "8/9"});
        checkServerWidget("widget-containers", new ServerWidget.Containers(),
            "Containers", "18/20", "running", 90,
            new String[] {"Restarting", "Stopped", "Container CPU"}, new String[] {"1", "1", "34%"});
        checkServerWidget("widget-agents", new ServerWidget.Agents(),
            "Coding agents", "1.84M", "tokens today\n68% cached", 68,
            new String[] {"Last 7 days", "Codex today", "Claude today"},
            new String[] {"8.72M tokens", "1.22M tokens", "620K tokens"});
        checkServerWidget("widget-services", new ServerWidget.Services(),
            "Services", "8/9", "healthy", 89,
            new String[] {"Public endpoints", "Internal services", "Scheduled backups"},
            new String[] {"3/3 healthy", "5/5 healthy", "Degraded"});
        checkServerWidget("widget-fleet", new ServerWidget.Fleet(),
            "Fleet & storage", "62%", "storage used\n1.24 / 2.00 TB", 62,
            new String[] {"Fleet CPU", "Fleet RAM", "Disks healthy"}, new String[] {"42%", "61%", "3/4"});
    }

    private void launch() throws Exception {
        if (display == null || !display.getDisplay().isValid())
            throw new IllegalStateException("Virtual display unavailable");
        int id = display.getDisplay().getDisplayId();
        Intent intent = new Intent(getTargetContext(), StatusActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK
                | Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS);
        if (id <= 0) throw new IllegalStateException("No isolated display");
        UiAutomation automation = getUiAutomation(UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
        ActivityMonitor monitor = addMonitor(StatusActivity.class.getName(), null, false);
        String command = "am start --display " + id + " -f " + intent.getFlags() + " -n "
            + intent.getComponent().flattenToShortString();
        try (var input = new android.os.ParcelFileDescriptor.AutoCloseInputStream(
                automation.executeShellCommand(command))) {
            byte[] buffer = new byte[2048];
            while (input.read(buffer) >= 0) { /* Drain the launch command. */ }
        }
        activity = waitForMonitorWithTimeout(monitor, 8000);
        if (activity == null) throw new IllegalStateException("Activity did not start");
        if (activity.getDisplay().getDisplayId() != id)
            throw new IllegalStateException("Wrong display");
        SystemClock.sleep(3000);
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int code = 0;
        try {
            File[] portraits = new File(getTargetContext().getFilesDir(), "portraits")
                .listFiles(file -> file.isFile() && file.getName().endsWith(".jpg"));
            if (portraits == null || portraits.length != 4)
                throw new IllegalStateException("Test requires four portrait JPEGs");
            Arrays.sort(portraits);
            runOnMainSync(() -> {
                reader = ImageReader.newInstance(WIDTH, HEIGHT, PixelFormat.RGBA_8888, 4);
                reader.setOnImageAvailableListener(this::readFrame, null);
                display = getTargetContext().getSystemService(DisplayManager.class)
                    .createVirtualDisplay("StatusDisplayTest", WIDTH, HEIGHT, 360,
                        reader.getSurface(), DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY
                            | DisplayManager.VIRTUAL_DISPLAY_FLAG_PRESENTATION);
            });
            // The mode the app will load. Selecting a portrait must not change it.
            File state = new File(getTargetContext().getFilesDir(), "display");
            List<String> saved = state.exists() ? Files.readAllLines(state.toPath()) : List.of();
            String restored = saved.size() > 1 && saved.get(1).equals("rotate") ? "rotate" : "fixed";
            launch();
            capture("dashboard", Offscreen::home);
            checkWidgets();
            tap(405, 1090);
            capture("status-board", frame -> board(frame) && !boardScrolled(frame));
            swipeUp(405, 1475, 850);
            capture("status-board-scrolled", frame -> board(frame) && boardScrolled(frame));
            runOnMainSync(activity::onBackPressed);
            waitForFrame("home after Back", Offscreen::home);
            if (activity.isFinishing()) throw new IllegalStateException("Back did not dismiss status board");
            tap(155, 1650);
            capture("gallery", frame -> selectedCard(frame) >= 0);
            tap(145, 1300);
            SystemClock.sleep(650);
            tap(310, 1300);
            // The second card's left edge lies between the two tap positions.
            capture("selection", frame -> {
                int left = selectedCard(frame);
                return left > 145 && left < 310;
            });
            String selected = portraits[1].getName();
            verifyState(selected, restored);
            tap(675, 1540);
            capture("rotation", frame -> selectedCard(frame) >= 0);
            verifyState(selected, restored.equals("fixed") ? "rotate" : "fixed");
            tap(675, 1540);
            SystemClock.sleep(650);
            verifyState(selected, restored);
            tap(650, 1080);
            capture("back", Offscreen::home);
            tap(685, 1650);
            capture("next", Offscreen::home);
            verifyState(portraits[2].getName(), restored);
            Activity first = activity;
            runOnMainSync(first::finishAndRemoveTask);
            for (int i = 0; !first.isDestroyed() && i < 80; i++) SystemClock.sleep(100);
            if (!first.isDestroyed()) throw new IllegalStateException("Activity did not finish");
            last = previous = null;
            launch();
            capture("reopened", Offscreen::home);
            tap(155, 1650);
            capture("reopened-gallery", frame -> selectedCard(frame) >= 0);
            runOnMainSync(activity::onBackPressed);
            capture("dismissed", Offscreen::home);
            if (activity.isFinishing()) throw new IllegalStateException("Back did not dismiss gallery");
            result.putInt("frames", frames);
            code = -1;
        } catch (Exception error) {
            result.putString("failure", error.toString());
        } finally {
            runOnMainSync(() -> {
                if (activity != null) activity.finishAndRemoveTask();
                if (display != null) display.release();
                if (reader != null) reader.close();
            });
            finish(code, result);
        }
    }
}
