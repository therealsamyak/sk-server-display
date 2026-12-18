package io.github.therealsamyak.serverstatusdisplay;

import android.app.ActivityManager;
import android.content.Context;
import android.os.BatteryManager;
import android.os.StatFs;

// One local sample shared by the foreground dashboard and the launcher widget.
final class PhoneMetrics {
    final ActivityManager.MemoryInfo ram = new ActivityManager.MemoryInfo();
    final StatFs disk;
    final int battery;
    final boolean charging;

    PhoneMetrics(Context context) {
        context.getSystemService(ActivityManager.class).getMemoryInfo(ram);
        BatteryManager manager = context.getSystemService(BatteryManager.class);
        battery = manager.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
        charging = manager.isCharging();
        disk = new StatFs(context.getFilesDir().getPath());
    }
}
