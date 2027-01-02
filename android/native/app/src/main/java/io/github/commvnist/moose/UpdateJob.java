package io.github.commvnist.moose;

import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.util.Log;
import java.io.IOException;

/**
 * Looks for updates once a day, whether or not the app is opened, and has the
 * one that is due fetched on Wi-Fi and installed while nobody looks at the
 * app. Android runs it when it suits the phone, and keeps it over restarts.
 */
public final class UpdateJob extends JobService {
    private static final int DAILY = 1;
    private static final int INSTALL = 2;
    private static final long AGAIN_MS = 3600_000;

    /** For the app as released only. From either process. */
    static void schedule(Context context) {
        JobScheduler jobs = context.getSystemService(JobScheduler.class);
        if (!Updates.isRelease(context) || jobs.getPendingJob(DAILY) != null) return;
        jobs.schedule(new JobInfo.Builder(DAILY, new ComponentName(context, UpdateJob.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPeriodic(Releases.DAY_MS)
                .setPersisted(true)
                .build());
    }

    /** Has the version that is due fetched and installed, from `after` on. */
    private static void later(Context context, long after) {
        context.getSystemService(JobScheduler.class).schedule(new JobInfo.Builder(INSTALL, new ComponentName(context, UpdateJob.class))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
                .setMinimumLatency(after)
                .setPersisted(true)
                .build());
    }

    /** After the person chose: the one that is due needn't wait for tomorrow. */
    static void chosen(Context context) {
        later(context, 60_000);
    }

    @Override
    public boolean onStartJob(JobParameters job) {
        new Thread(() -> {
            try {
                if (job.getJobId() == DAILY) look();
                else install();
            } catch (IOException | RuntimeException e) {
                // Of any kind: this process is the one that brings the notifications.
                Log.i("Moose", "couldn't look for updates", e);
            }
            jobFinished(job, false);
        }, "update").start();
        return true;
    }

    @Override
    public boolean onStopJob(JobParameters job) {
        // The thread ends by itself with the connection; tomorrow is another day.
        return job.getJobId() == INSTALL;
    }

    private void look() throws IOException {
        AppUpdate update = new AppUpdate(this);
        synchronized (AppUpdate.LOCK) {
            UpdateNotes notes = update.look();
            boolean missing = notes.isMissing(System.currentTimeMillis());
            if (notes.hides != null && !notes.hides.told()) {
                notes.hides = new UpdateNotes.Hides(notes.hides.version(), notes.hides.fork(), true);
                notes.write();
                UpdateReceiver.tell(this, notes.hides.version(), R.string.update_hides, null);
                return;
            }
            if (missing && !notes.missing.told()) {
                notes.missing = new UpdateNotes.Missing(notes.missing.since(), true);
                notes.write();
                UpdateReceiver.tell(this, notes.ran, R.string.update_missing, null);
                return;
            }
            if (notes.waiting.isEmpty()) {
                if (notes.hides == null && !missing) UpdateReceiver.untell(this);
                return;
            }
            Releases.Waiting due = Releases.due(notes.waiting, notes.failed);
            if (Boolean.TRUE.equals(notes.auto) && update.silent()) {
                if (due != null) later(this, 0);
                return;
            }
            // Told once of each: at once where the person only wants to know, else when it is due.
            Releases.Waiting about = Boolean.TRUE.equals(notes.auto) ? due : notes.waiting.get(0);
            if (about == null || about.version().equals(notes.told)) return;
            notes.told = about.version();
            notes.write();
            UpdateReceiver.tell(this, about.version(), R.string.update_available, null);
        }
    }

    private void install() throws IOException {
        AppUpdate update = new AppUpdate(this);
        synchronized (AppUpdate.LOCK) {
            UpdateNotes notes = update.look();
            Releases.Waiting due = Releases.due(notes.waiting, notes.failed);
            if (due == null || !Boolean.TRUE.equals(notes.auto) || !update.silent()) return;
            try {
                update.fetch(due);
                if (update.outOfSight()) update.install();
                else later(this, AGAIN_MS);
            } catch (UpdateFailure e) {
                Log.w("Moose", "the update can't be installed", e);
                UpdateReceiver.failed(this, due.version(), e.why);
            }
        }
    }
}
