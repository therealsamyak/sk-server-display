package io.github.therealsamyak.serverstatusdisplay;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.text.format.DateFormat;
import android.widget.RemoteViews;
import java.util.Date;

public final class StatusWidget extends AppWidgetProvider {
    private static final String REFRESH = "io.github.therealsamyak.serverstatusdisplay.REFRESH";

    private static String used(long available, long total) {
        if (total <= 0) return "—";
        return Math.round(100.0 * (total - Math.min(total, Math.max(0, available))) / total) + "%";
    }

    static RemoteViews snapshot(Context context) {
        PhoneMetrics data = new PhoneMetrics(context);
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.status_widget);
        String battery = data.battery >= 0 && data.battery <= 100 ? data.battery + "%" : "—";
        views.setTextViewText(R.id.battery, (data.charging ? "Charging  " : "Battery  ") + battery);
        views.setTextViewText(R.id.usage, "RAM  " + used(data.ram.availMem, data.ram.totalMem)
            + "     Storage  " + used(data.disk.getAvailableBytes(), data.disk.getTotalBytes()));
        String time = DateFormat.getTimeFormat(context).format(new Date());
        views.setTextViewText(R.id.refresh, "Updated " + time + "    ·    Tap to refresh");
        views.setOnClickPendingIntent(R.id.refresh, PendingIntent.getBroadcast(context, 0,
            new Intent(context, StatusWidget.class).setAction(REFRESH), PendingIntent.FLAG_IMMUTABLE));
        views.setOnClickPendingIntent(R.id.card, PendingIntent.getActivity(context, 0,
            new Intent(context, StatusActivity.class), PendingIntent.FLAG_IMMUTABLE));
        return views;
    }

    @Override public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        if (ids.length > 0) manager.updateAppWidget(ids, snapshot(context));
    }

    @Override public void onReceive(Context context, Intent intent) {
        if (REFRESH.equals(intent.getAction())) {
            AppWidgetManager manager = AppWidgetManager.getInstance(context);
            onUpdate(context, manager, manager.getAppWidgetIds(new ComponentName(context, getClass())));
        } else {
            super.onReceive(context, intent);
        }
    }
}
