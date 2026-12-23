package cool.cnb.yonder;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.IBinder;

/**
 * dataSync foreground service for file transfers.
 * Manifest declaration (injected by packaging step):
 *   android:foregroundServiceType="dataSync", android:exported="false", stopWithTask=false
 * Required permissions: POST_NOTIFICATIONS, FOREGROUND_SERVICE, FOREGROUND_SERVICE_DATA_SYNC.
 * POST_NOTIFICATIONS denial does NOT block startForeground or transfers.
 */
public class TransferService extends Service {
    public static final String ACTION_START = "cool.cnb.yonder.transfer.START";
    public static final String ACTION_UPDATE = "cool.cnb.yonder.transfer.UPDATE";
    public static final String ACTION_STOP = "cool.cnb.yonder.transfer.STOP";

    public static final String CHANNEL_ID = "yonder_transfers";
    public static final int NOTIFICATION_ID = 4201;
    private static volatile String channelName = "Transfers";

    public static void setChannelName(String name) {
        if (name != null && name.length() > 0) {
            channelName = name;
        }
    }

    public static final String EXTRA_TITLE = "title";
    public static final String EXTRA_BODY = "body";
    public static final String EXTRA_PROGRESS = "progress";
    public static final String EXTRA_MAX = "max";

    // STOP_FOREGROUND_REMOVE (=1) and FLAG_IMMUTABLE (=0x04000000) as compile-time literals
    // so javac inlines them and bytecode never references newer framework fields.
    private static final int STOP_FOREGROUND_REMOVE_VALUE = 1;
    private static final int FLAG_IMMUTABLE_VALUE = 0x04000000;
    private static final int FOREGROUND_SERVICE_TYPE_DATA_SYNC_VALUE = 1;

    private volatile boolean inForeground = false;

    public static boolean start(Context ctx, String title, String body,
                                int progress, int max) {
        if (ctx == null) {
            return false;
        }
        Intent i = buildIntent(ctx, ACTION_START, title, body, progress, max);
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                ctx.startForegroundService(i);
            } else {
                ctx.startService(i);
            }
            return true;
        } catch (Exception e) {
            // Catches IllegalStateException / ForegroundServiceStartNotAllowedException (API 31+)
            // and SecurityException without naming high-API exception classes in bytecode.
            return false;
        }
    }

    public static boolean update(Context ctx, String title, String body,
                                 int progress, int max) {
        if (ctx == null) {
            return false;
        }
        Intent i = buildIntent(ctx, ACTION_UPDATE, title, body, progress, max);
        try {
            ctx.startService(i);
            return true;
        } catch (Exception e) {
            return false;
        }
    }

    public static boolean stop(Context ctx) {
        if (ctx == null) {
            return false;
        }
        Intent i = new Intent(ctx, TransferService.class).setAction(ACTION_STOP);
        try {
            ctx.startService(i);
            return true;
        } catch (Exception e) {
            try {
                ctx.stopService(i);
                return true;
            } catch (Exception e2) {
                return false;
            }
        }
    }

    private static Intent buildIntent(Context ctx, String action, String title,
                                      String body, int progress, int max) {
        Intent i = new Intent(ctx, TransferService.class).setAction(action);
        i.putExtra(EXTRA_TITLE, title == null ? "" : title);
        i.putExtra(EXTRA_BODY, body == null ? "" : body);
        i.putExtra(EXTRA_PROGRESS, progress);
        i.putExtra(EXTRA_MAX, max);
        return i;
    }

    private void ensureChannel() {
        if (Build.VERSION.SDK_INT < 26) {
            return;
        }
        try {
            NotificationManager nm =
                    (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            if (nm != null) {
                NotificationChannel ch = new NotificationChannel(
                        CHANNEL_ID, channelName, NotificationManager.IMPORTANCE_LOW);
                ch.setShowBadge(false);
                nm.createNotificationChannel(ch);
            }
        } catch (Exception ignored) {
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        ensureChannel();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent != null ? intent.getAction() : null;
        if (ACTION_STOP.equals(action)) {
            stopInternal();
            return START_NOT_STICKY;
        }

        String title = "";
        String body = "";
        int progress = -1;
        int max = 100;
        if (intent != null) {
            String t = intent.getStringExtra(EXTRA_TITLE);
            if (t != null) {
                title = t;
            }
            String b = intent.getStringExtra(EXTRA_BODY);
            if (b != null) {
                body = b;
            }
            progress = intent.getIntExtra(EXTRA_PROGRESS, -1);
            max = intent.getIntExtra(EXTRA_MAX, 100);
        }

        Notification n = buildNotification(title, body, progress, max);
        try {
            if (!inForeground) {
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(NOTIFICATION_ID, n,
                            FOREGROUND_SERVICE_TYPE_DATA_SYNC_VALUE);
                } else {
                    startForeground(NOTIFICATION_ID, n);
                }
                inForeground = true;
            } else {
                NotificationManager nm =
                        (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                if (nm != null) {
                    nm.notify(NOTIFICATION_ID, n);
                }
            }
        } catch (Exception e) {
            inForeground = false;
        }
        return START_NOT_STICKY;
    }

    private Notification buildNotification(String title, String body,
                                           int progress, int max) {
        ensureChannel();
        Notification.Builder b = new Notification.Builder(this, CHANNEL_ID);
        int icon = getResources().getIdentifier("yonder_mark", "drawable", getPackageName());
        if (icon == 0) {
            icon = android.R.drawable.stat_sys_download;
        }
        b.setSmallIcon(icon);
        b.setContentTitle(title);
        b.setContentText(body);
        b.setOnlyAlertOnce(true);
        b.setOngoing(true);
        b.setCategory(Notification.CATEGORY_PROGRESS);
        if (progress >= 0 && max > 0) {
            b.setProgress(max, Math.min(progress, max), false);
        } else {
            b.setProgress(0, 0, true);
        }
        try {
            Intent launch = getPackageManager().getLaunchIntentForPackage(getPackageName());
            if (launch != null) {
                launch.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP
                        | Intent.FLAG_ACTIVITY_CLEAR_TOP);
                b.setContentIntent(PendingIntent.getActivity(this, 0, launch,
                        FLAG_IMMUTABLE_VALUE | PendingIntent.FLAG_UPDATE_CURRENT));
            }
        } catch (Exception ignored) {
        }
        return b.build();
    }

    public void handleTimeout() {
        stopInternal();
    }

    @Override
    public void onTimeout(int startId) {
        // Never call super.onTimeout: framework implementation throws a timeout exception.
        handleTimeout();
    }

    @Override
    public void onTimeout(int startId, int fgsType) {
        // Never call super.onTimeout: framework implementation throws a timeout exception.
        handleTimeout();
    }

    private void stopInternal() {
        inForeground = false;
        try {
            stopForeground(STOP_FOREGROUND_REMOVE_VALUE);
        } catch (Exception ignored) {
        }
        stopSelf();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onDestroy() {
        inForeground = false;
        super.onDestroy();
    }
}
