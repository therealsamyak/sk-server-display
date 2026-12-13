package io.github.therealsamyak.serverstatusdisplay;

import android.app.ActivityManager;
import android.os.*;
import java.util.TimeZone;
import android.view.*;

public final class StatusActivity extends android.app.Activity implements SurfaceHolder.Callback {
    static { System.loadLibrary("status_display"); }
    private native void start(String files);
    private static native void surface(Surface surface, float density);
    private static native void active(boolean resumed);
    private static native void touch(int action, float x, float y);
    private static native boolean back();
    private SurfaceView view;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        start(getFilesDir().getAbsolutePath());
        view = new SurfaceView(this);
        view.getHolder().addCallback(this);
        view.setOnTouchListener((v, event) -> {
            int action = event.getActionMasked();
            if (action <= MotionEvent.ACTION_CANCEL) touch(action, event.getX(), event.getY());
            else if (action == MotionEvent.ACTION_POINTER_DOWN) touch(MotionEvent.ACTION_CANCEL, 0, 0);
            return true;
        });
        setContentView(view);
    }

    public View gpuiA11yHost() { return view; }
    public void surfaceCreated(SurfaceHolder holder) {
        surface(holder.getSurface(), getResources().getDisplayMetrics().density);
    }
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        surfaceCreated(holder);
    }
    public void surfaceDestroyed(SurfaceHolder holder) { surface(null, 0); }

    @Override public void onBackPressed() {
        if (!back()) super.onBackPressed();
    }

    private static native void metrics(int battery, boolean charging, long available,
        long total, long free, long capacity, long uptime, int offset);

    private final Handler ui = new Handler(Looper.getMainLooper());

    private void sample() {
        ActivityManager.MemoryInfo ram = new ActivityManager.MemoryInfo();
        getSystemService(ActivityManager.class).getMemoryInfo(ram);
        BatteryManager battery = getSystemService(BatteryManager.class);
        StatFs disk = new StatFs(getFilesDir().getPath());
        metrics(battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY),
            battery.isCharging(), ram.availMem, ram.totalMem, disk.getAvailableBytes(),
            disk.getTotalBytes(), SystemClock.elapsedRealtime() / 1000,
            TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000);
    }

    private final Runnable poll = new Runnable() {
        public void run() {
            sample();
            ui.postDelayed(this, 5000);
        }
    };

    @Override protected void onResume() {
        super.onResume();
        poll.run();
        active(true);
    }

    @Override protected void onPause() {
        active(false);
        ui.removeCallbacks(poll);
        super.onPause();
    }
}
