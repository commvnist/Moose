package io.github.commvnist.moose;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.service.notification.StatusBarNotification;
import androidx.core.app.NotificationCompat;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;

/**
 * The app's notifications of messages and of the account: those a push asks
 * for while it is closed (PushReceiver), and the page's own while nobody looks
 * at it (PushBridge). One for each place, as on the website.
 */
final class Notices {
    /** Opens the page its address names. */
    static final String ACTION_PLACE = "io.github.commvnist.moose.PLACE";

    private static final String MESSAGES = "messages";
    private static final String ACCOUNT = "account";
    static final int MESSAGE_ID = 10;
    static final int ACCOUNT_ID = 11;
    private static final int SIGN_IN_ID = 12;
    private static final int FRIENDS_ID = 16;
    static final int STOPPED_ID = 13;
    /** All the app's own, that of a call or the line among them, and room for two of those. */
    static final int MOST = 48;

    private final Context context;
    private final NotificationManager manager;

    Notices(Context context) {
        this.context = context;
        manager = context.getSystemService(NotificationManager.class);
    }

    void show(Pushes.Notice notice) {
        PushBook.Place place = notice.place();
        String name = place == null ? null : place.name();
        switch (notice.what()) {
            case ACCOUNT -> show(ACCOUNT, ACCOUNT_ID, notice.origin(), null, false, context.getString(R.string.notice_password), context.getString(R.string.notice_not_you));
            case FRIENDS -> show(ACCOUNT, FRIENDS_ID, notice.origin(), null, false, context.getString(R.string.notice_friends), context.getString(R.string.notice_friends_changed));
            case SIGN_IN -> show(ACCOUNT, SIGN_IN_ID, notice.origin(), null, false, context.getString(R.string.notice_sign_in), context.getString(R.string.notice_not_you));
            case STOPPED -> show(MESSAGES, STOPPED_ID, notice.origin(), null, false, context.getString(R.string.notice_stopped), context.getString(R.string.notice_stopped_why));
            default -> show(MESSAGES, MESSAGE_ID, notice.origin(), place == null ? null : place.place(), place != null && place.conversation(),
                    context.getString(notice.what() == Pushes.What.MENTION ? R.string.notice_mention : R.string.notice_message),
                    name == null || name.isEmpty() ? context.getString(R.string.notice_open) : context.getString(R.string.notice_in, name));
        }
    }

    /** One of the page's own, whose words it chose. */
    void show(String origin, String place, boolean conversation, String title, String body) {
        show(MESSAGES, MESSAGE_ID, origin, place, conversation, title, body);
    }

    private void show(String channel, int id, String origin, String place, boolean conversation, String title, String body) {
        manager.createNotificationChannel(new NotificationChannel(MESSAGES, context.getString(R.string.messages_channel), NotificationManager.IMPORTANCE_HIGH));
        manager.createNotificationChannel(new NotificationChannel(ACCOUNT, context.getString(R.string.account_channel), NotificationManager.IMPORTANCE_HIGH));
        String url = origin + "/" + (place == null ? "" : "?open=" + Uri.encode(place) + "&c=" + (conversation ? 1 : 0));
        Intent open = new Intent(ACTION_PLACE, Uri.parse(url), context, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        // On a locked screen that hides what is private, Android shows this one.
        Notification hidden = new NotificationCompat.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notice)
                .setContentTitle(id == MESSAGE_ID ? context.getString(R.string.notice_message) : title)
                .build();
        makeRoom(tag(origin, place), id);
        manager.notify(tag(origin, place), id, new NotificationCompat.Builder(context, channel)
                .setSmallIcon(R.drawable.ic_notice)
                .setContentTitle(title)
                .setContentText(body)
                .setStyle(new NotificationCompat.BigTextStyle().bigText(body))
                .setContentIntent(PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE))
                .setCategory(id == MESSAGE_ID ? NotificationCompat.CATEGORY_MESSAGE : NotificationCompat.CATEGORY_STATUS)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .setPublicVersion(hidden)
                .setOnlyAlertOnce(true)
                .setAutoCancel(true)
                .build());
    }

    /** Android drops what an app shows beyond 50 without a word, so the oldest message makes room for a new one. */
    private void makeRoom(String tag, int id) {
        List<Shown> all = new ArrayList<>();
        for (StatusBarNotification each : manager.getActiveNotifications()) all.add(new Shown(each.getTag(), each.getId(), each.getPostTime()));
        for (Shown over : tooMany(all, tag, id)) manager.cancel(over.tag(), over.id());
    }

    record Shown(String tag, int id, long since) {}

    /** Which of `all` go before one more is shown: messages only, the oldest first. */
    static List<Shown> tooMany(List<Shown> all, String tag, int id) {
        // It takes the place of the one before.
        if (all.stream().anyMatch(each -> each.id() == id && tag.equals(each.tag()))) return List.of();
        return all.stream().filter(each -> each.id() == MESSAGE_ID).sorted(Comparator.comparingLong(Shown::since)).limit(Math.max(0, all.size() - MOST + 1)).toList();
    }

    /** Takes away the one of `place`. */
    void close(String origin, String place) {
        manager.cancel(tag(origin, place), MESSAGE_ID);
    }

    /** The page of `origin` is before the person and shows itself what is new. What concerns the account stays until it is opened. */
    void opened(String origin) {
        for (StatusBarNotification each : manager.getActiveNotifications()) {
            if (shownBy(origin, each.getTag(), each.getId())) manager.cancel(each.getTag(), each.getId());
        }
    }

    /** Takes away all of the page at `origin`. */
    void clear(String origin) {
        for (StatusBarNotification each : manager.getActiveNotifications()) {
            if (of(origin, each.getTag())) manager.cancel(each.getTag(), each.getId());
        }
    }

    /** Whether the page of `origin`, looked at, shows itself what this notification is about. */
    static boolean shownBy(String origin, String tag, int id) {
        return of(origin, tag) && (id == MESSAGE_ID || id == STOPPED_ID);
    }

    private static boolean of(String origin, String tag) {
        return tag != null && tag.startsWith(tag(origin, null));
    }

    static String tag(String origin, String place) {
        return origin + " " + (place == null ? "" : place);
    }
}
