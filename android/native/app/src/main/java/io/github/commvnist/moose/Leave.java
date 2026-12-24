package io.github.commvnist.moose;

/**
 * Ends the call once the person asked for it, whether or not the page plays
 * along: one that answers but doesn't leave is loaded anew; one that gives no
 * sign at all, and so couldn't be loaded anew either, goes with the app's
 * process, which holds the microphone. A slow page that wasn't asked to leave
 * is left alone.
 */
final class Leave {
    /** How long the page has to leave before it is loaded anew, which ends any call. */
    static final long LEFT_MS = 3_000;
    /** How long it has to give any sign. */
    static final long SILENT_MS = 5_000;

    interface Phone {
        /** Tells the page to leave, and runs `answered` once it has heard that. */
        void tell(Runnable answered);
        void later(Runnable what, long ms);
        void forget(Runnable what);
        void reload();
        void end();
    }

    private final Phone phone;
    private final Runnable late;
    private final Runnable silent;
    private int asked;

    Leave(Phone phone) {
        this.phone = phone;
        late = phone::reload;
        silent = phone::end;
    }

    void ask() {
        over();
        int now = asked;
        phone.later(late, LEFT_MS);
        phone.later(silent, SILENT_MS);
        phone.tell(() -> {
            if (now == asked) phone.forget(silent);
        });
    }

    /** The call is over, or its page gone. */
    void over() {
        asked++;
        phone.forget(late);
        phone.forget(silent);
    }
}
