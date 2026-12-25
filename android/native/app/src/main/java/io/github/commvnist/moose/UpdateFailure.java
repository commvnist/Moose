package io.github.commvnist.moose;

import android.content.pm.PackageInstaller;

/** Why an update wasn't installed, as the person is told. */
final class UpdateFailure extends Exception {
    enum Why {
        /** No answer, or cut off. */
        OFFLINE(R.string.update_offline),
        /** Not the file that was signed, or not this app. */
        CHANGED(R.string.update_changed),
        FULL(R.string.update_full),
        /** The phone, or something on it, allows no such installs. */
        BLOCKED(R.string.update_blocked),
        /** Android lets only makers known to Google install apps here (from Android 16 on, where Google has it so). */
        UNKNOWN_MAKER(R.string.update_unknown_maker),
        /** The person said no, or closed the question. */
        ABORTED(R.string.update_aborted),
        OTHER(R.string.update_other);

        final int text;

        Why(int text) {
            this.text = text;
        }

        static Why of(String name) {
            for (Why each : values()) if (each.name().equals(name)) return each;
            return OTHER;
        }

        /** What Android's answer to an install means. */
        static Why of(int status) {
            return switch (status) {
                case PackageInstaller.STATUS_FAILURE_ABORTED -> ABORTED;
                case PackageInstaller.STATUS_FAILURE_BLOCKED -> BLOCKED;
                case PackageInstaller.STATUS_FAILURE_STORAGE -> FULL;
                default -> OTHER;
            };
        }
    }

    final Why why;

    UpdateFailure(Why why) {
        this(why, null);
    }

    UpdateFailure(Why why, Exception cause) {
        super(why.name(), cause);
        this.why = why;
    }
}
