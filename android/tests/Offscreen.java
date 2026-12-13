package io.github.therealsamyak.serverstatusdisplay;

import android.app.*;
import android.content.Intent;
import android.hardware.display.*;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.view.View;
import android.widget.FrameLayout;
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

// App-owned virtual display only. Never mirror a device display or inject system input.
public final class Offscreen extends Instrumentation {
    private static final int WIDTH = 810, HEIGHT = 1755;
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

    private void capture(String name) throws Exception {
        SystemClock.sleep(1500);
        Bitmap frame = last;
        if (frame == null || frame.sameAs(previous)) throw new IllegalStateException("No new frame for " + name);
        previous = frame;
        try (FileOutputStream out = new FileOutputStream(new File(getTargetContext().getCacheDir(), name + ".png"))) {
            frame.compress(Bitmap.CompressFormat.PNG, 100, out);
        }
    }

    private void tap(float x, float y) {
        long down = SystemClock.uptimeMillis();
        for (int action : new int[] {MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP}) {
            runOnMainSync(() -> {
                MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0);
                activity.dispatchTouchEvent(event);
                event.recycle();
            });
            SystemClock.sleep(80);
        }
    }

    private void checkWidget() throws Exception {
        Bitmap image = Bitmap.createBitmap(720, 270, Bitmap.Config.ARGB_8888);
        runOnMainSync(() -> {
            View card = StatusWidget.snapshot(activity).apply(activity, new FrameLayout(activity));
            activity.addContentView(card, new FrameLayout.LayoutParams(image.getWidth(), image.getHeight()));
            card.measure(View.MeasureSpec.makeMeasureSpec(image.getWidth(), View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(image.getHeight(), View.MeasureSpec.EXACTLY));
            card.layout(0, 0, image.getWidth(), image.getHeight());
            TextView usage = card.findViewById(R.id.usage);
            if (!usage.getText().toString().contains("Storage") || !card.findViewById(R.id.refresh).isClickable())
                throw new IllegalStateException("Missing widget data or refresh action");
            TextView clock = card.findViewById(R.id.clock);
            clock.onVisibilityAggregated(true);
            if (clock.getText().length() == 0) throw new IllegalStateException("Missing clock");
            card.draw(new Canvas(image));
            ((android.view.ViewGroup) card.getParent()).removeView(card);
        });
        try (FileOutputStream out = new FileOutputStream(new File(getTargetContext().getCacheDir(), "widget.png"))) {
            image.compress(Bitmap.CompressFormat.PNG, 100, out);
        }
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
            launch();
            capture("dashboard");
            checkWidget();
            tap(155, 1650);
            capture("gallery");
            tap(145, 1300);
            SystemClock.sleep(650);
            tap(310, 1300);
            capture("selection");
            String selected = portraits[1].getName();
            File state = new File(getTargetContext().getFilesDir(), "display");
            String restored = Files.readAllLines(state.toPath()).get(1);
            verifyState(selected, restored);
            tap(675, 1540);
            capture("rotation");
            verifyState(selected, restored.equals("fixed") ? "rotate" : "fixed");
            tap(675, 1540);
            SystemClock.sleep(650);
            verifyState(selected, restored);
            tap(650, 1080);
            capture("back");
            tap(685, 1650);
            capture("next");
            verifyState(portraits[2].getName(), restored);
            Activity first = activity;
            runOnMainSync(first::finishAndRemoveTask);
            for (int i = 0; !first.isDestroyed() && i < 80; i++) SystemClock.sleep(100);
            if (!first.isDestroyed()) throw new IllegalStateException("Activity did not finish");
            last = previous = null;
            launch();
            capture("reopened");
            tap(155, 1650);
            capture("reopened-gallery");
            runOnMainSync(activity::onBackPressed);
            capture("dismissed");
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
