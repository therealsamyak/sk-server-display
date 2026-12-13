package io.github.therealsamyak.serverstatusdisplay;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.Context;
import android.content.Intent;
import android.widget.RemoteViews;

public abstract class ServerWidget extends AppWidgetProvider {
    private static final String CONTAINERS_RUNNING = "18/20";
    private static final String AGENT_TOKENS_TODAY = "1.84M";
    private static final String SERVICES_HEALTHY = "8/9";
    private static final int HEALTHY = 0xff87e6ce;
    private static final int ATTENTION = 0xffffcd8d;
    private static final int NEUTRAL = 0xfff1f7fc;

    private static final class Detail {
        final String name;
        final String value;
        final int color;

        Detail(String name, String value, int color) {
            this.name = name;
            this.value = value;
            this.color = color;
        }
    }

    enum Card {
        OVERVIEW("Server overview", "5/6", "hosts online", 83,
            new Detail("Containers running", CONTAINERS_RUNNING, NEUTRAL),
            new Detail("Agent tokens today", AGENT_TOKENS_TODAY, NEUTRAL),
            new Detail("Services healthy", SERVICES_HEALTHY, NEUTRAL)),
        CONTAINERS("Containers", CONTAINERS_RUNNING, "running", 90,
            new Detail("Restarting", "1", ATTENTION),
            new Detail("Stopped", "1", ATTENTION),
            new Detail("Container CPU", "34%", NEUTRAL)),
        AGENTS("Coding agents", AGENT_TOKENS_TODAY, "tokens today\n68% cached", 68,
            new Detail("Last 7 days", "8.72M tokens", NEUTRAL),
            new Detail("Codex today", "1.22M tokens", NEUTRAL),
            new Detail("Claude today", "620K tokens", NEUTRAL)),
        SERVICES("Services", SERVICES_HEALTHY, "healthy", 89,
            new Detail("Public endpoints", "3/3 healthy", HEALTHY),
            new Detail("Internal services", "5/5 healthy", HEALTHY),
            new Detail("Scheduled backups", "Degraded", ATTENTION)),
        FLEET("Fleet & storage", "62%", "storage used\n1.24 / 2.00 TB", 62,
            new Detail("Fleet CPU", "42%", NEUTRAL),
            new Detail("Fleet RAM", "61%", NEUTRAL),
            new Detail("Disks healthy", "3/4", ATTENTION));

        final String title;
        final String value;
        final String caption;
        final int percent;
        final Detail[] details;

        Card(String title, String value, String caption, int percent, Detail... details) {
            this.title = title;
            this.value = value;
            this.caption = caption;
            this.percent = percent;
            this.details = details;
        }
    }

    public static final class Overview extends ServerWidget {
        public Overview() { super(Card.OVERVIEW); }
    }

    public static final class Containers extends ServerWidget {
        public Containers() { super(Card.CONTAINERS); }
    }

    public static final class Agents extends ServerWidget {
        public Agents() { super(Card.AGENTS); }
    }

    public static final class Services extends ServerWidget {
        public Services() { super(Card.SERVICES); }
    }

    public static final class Fleet extends ServerWidget {
        public Fleet() { super(Card.FLEET); }
    }

    private final Card card;

    private ServerWidget(Card card) {
        this.card = card;
    }

    static RemoteViews snapshot(Context context, Card card) {
        RemoteViews views = new RemoteViews(context.getPackageName(), R.layout.server_widget);
        views.setTextViewText(R.id.server_title, card.title);
        views.setTextViewText(R.id.server_value, card.value);
        views.setTextViewText(R.id.server_caption, card.caption);
        views.setProgressBar(R.id.server_meter, 100, card.percent, false);
        views.removeAllViews(R.id.server_details);
        for (Detail detail : card.details) {
            RemoteViews row = new RemoteViews(context.getPackageName(), R.layout.server_widget_detail);
            row.setTextViewText(R.id.detail_name, detail.name);
            row.setTextViewText(R.id.detail_value, detail.value);
            row.setTextColor(R.id.detail_value, detail.color);
            views.addView(R.id.server_details, row);
        }
        views.setOnClickPendingIntent(R.id.server_card, PendingIntent.getActivity(context, 0,
            new Intent(context, StatusActivity.class), PendingIntent.FLAG_IMMUTABLE));
        return views;
    }

    @Override public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        if (ids.length > 0) manager.updateAppWidget(ids, snapshot(context, card));
    }
}
