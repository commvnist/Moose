package io.github.commvnist.moose;

/**
 * Moving an account to another server: the account's page asks for the one
 * window it may open, at that server's page `/move`, and the two pages talk
 * to each other in it, as in a browser (web/src/Settings.tsx `startMove`,
 * web/src/entry/Onboarding.tsx `MoveHere`). Nothing of the account passes through here.
 * Once the account is at the new home, that server's page takes the
 * place of the account's, which first tells the old home where it went.
 * On the main thread alone.
 */
final class Moves {
    /** What the account's page hears. */
    static final String READY = "ready";
    static final String REFUSED = "refused";
    static final String ENDED = "ended";

    /** How long the page may take to open its window: it does so at once. */
    static final long OPENS_MS = 10_000;
    /** How long the account's page may take to tell the old home: it looks again after 10 seconds. Later that waits for the next time it is open. */
    static final long TELLS_MS = 25_000;
    /** How long nobody may stop while the account is being made. After that no answer may ever come. */
    static final long MAKES_MS = 60_000;

    interface Phone {
        /** Whether the view's page may open windows at all. */
        void windows(boolean may);
        /** Tells the account's page how its window stands. */
        void tell(String what);
        /** The account is at `origin` now: keeps that server, and covers the window, whose page has nothing more to ask. */
        void arrived(String origin);
        /** Takes the window away, if there is one. */
        void close();
        /** Opens `url` in the app's own view. */
        void open(String url);
        /** The server that may have made an account though no answer said so, and of which the person hasn't read, or null. Kept also when the app is ended. */
        String unclear();
        void unclear(String origin);
        /** The home an account left that may not know of it yet, and of which the person hasn't read, or null. Kept likewise. */
        String untold();
        void untold(String origin);
        void later(Runnable what, long ms);
        void forget(Runnable what);
    }

    private final Phone phone;
    private final Runnable lapse = this::stop;
    private final Runnable finish = this::finish;
    private final Runnable slow = this::slow;
    /** The server the account is at until then. */
    private String from;
    /** The address asked for, until its window opens. */
    private String asked;
    /** The address the window was opened for, while there is one. */
    private String at;
    /** Whether the new home is being asked to make the account: ended now, it may have it while nobody here knows. */
    private boolean making;
    /** Whether the window's page said how it stands: it keeps every try that got no answer (web/src/shared/moveTries.ts), also of an earlier window. */
    private boolean heard;
    /** Whether the page that asked is gone, so that nobody is left to tell the old home now. */
    private boolean alone;
    /** Whether the account is at the new home. */
    private boolean arrived;
    /** Whether the account's page has done its part. */
    private boolean done;
    /** Whether the old home knows of the move. */
    private boolean knows;

    Moves(Phone phone) {
        this.phone = phone;
    }

    /** The page at `from` asks for a window at `to`. */
    void ask(String from, String to) {
        if (at != null || !Routes.mayMove(from, to)) {
            phone.tell(REFUSED);
            return;
        }
        phone.forget(lapse);
        asked = to;
        this.from = Routes.appOrigin(from);
        phone.windows(true);
        phone.later(lapse, OPENS_MS);
        phone.tell(READY);
    }

    /** Whether the page may open a window now: the one it asked for, once. `byPerson`: it follows from a tap. */
    boolean opens(boolean byPerson) {
        if (asked == null) return false;
        if (!byPerson) {
            stop();
            return false;
        }
        phone.forget(lapse);
        phone.windows(false);
        at = asked;
        asked = null;
        return true;
    }

    /** Whether the app's own view heads for the address asked for, as where it took no notice yet that it may open windows. */
    boolean strays(String url) {
        if (asked == null || !asked.equals(url)) return false;
        stop();
        return true;
    }

    /** Whether the window may load `url`: the very page it was opened for, also anew. */
    boolean loads(String url) {
        return at != null && !arrived && at.equals(url);
    }

    /** The server whose page the window is for, or null while there is none. */
    String to() {
        return at == null ? null : Routes.appOrigin(at);
    }

    /** Whether the window's page is done, and only the account's has something left to do. */
    boolean arrived() {
        return arrived;
    }

    /** Whether the person may stop: not while the account is being made, nor after. */
    boolean mayStop() {
        return !making && !arrived;
    }

    /** The window's page starts to make the account, and says how that went. Until it does, the account may be there. */
    void making() {
        if (at == null || arrived) return;
        phone.forget(slow);
        heard = true;
        making = true;
        phone.unclear(to());
        phone.later(slow, MAKES_MS);
    }

    /** The account isn't there for all the window's page knows: not by this try, nor by one before. */
    void failed() {
        if (at == null || arrived) return;
        phone.forget(slow);
        heard = true;
        making = false;
        if (to().equals(phone.unclear())) phone.unclear(null);
        if (alone) stop();
    }

    /** No answer came, to this try or to one before. */
    void lost() {
        if (at == null || arrived) return;
        phone.forget(slow);
        heard = true;
        making = false;
        phone.unclear(to());
        if (alone) stop();
    }

    /** The window's page is loaded anew: it hears no answer any more to what it asked for. */
    void reloaded() {
        phone.forget(slow);
        making = false;
    }

    /** The answer takes long, and may still come: the window stays, and the person may stop. */
    private void slow() {
        making = false;
        if (alone) stop();
    }

    /** Whether the server of the window may have made the account. */
    boolean unsure() {
        return at != null && to().equals(phone.unclear());
    }

    /** Whether nothing has changed yet, for sure. */
    boolean untouched() {
        return heard && !making && !arrived && !unsure();
    }

    /** The server to tell the person of, which may have made the account in a window that is gone, or null. */
    String owed() {
        return at == null ? phone.unclear() : null;
    }

    /** They read it. */
    void read() {
        phone.unclear(null);
    }

    /** The old home to tell the person of, as it may not know yet that the account moved, or null. */
    String untold() {
        return at == null ? phone.untold() : null;
    }

    void readUntold() {
        phone.untold(null);
    }

    /** The page that asked is gone, as where it locked itself. What it started ends with it, and the account's keys leave the window, but for an account that is being made: the window's page then says how that went. */
    void left() {
        if (mayStop()) {
            stop();
            return;
        }
        alone = true;
        if (arrived) phone.later(finish, 0);
    }

    /**
     * The window's page is at `url` now. It leaves `/move` for the app's root
     * only once it made the account there and stored it (entry/Onboarding.tsx `onDone`);
     * where this phone has another account there, it stays and says so.
     */
    void shows(String url) {
        if (at == null || arrived || !Routes.isAppRoot(url) || !Routes.appOrigin(url).equals(to())) return;
        arrived = true;
        phone.arrived(to());
        if (!done || !knows) phone.untold(from);
        phone.unclear(null);
        phone.forget(slow);
        if (done || alone) finish();
        else phone.later(finish, TELLS_MS);
    }

    /** The account's page followed the move, and tried to tell the old home, which `knows` now or doesn't. */
    void told(boolean knows) {
        if (at == null) return;
        done = true;
        this.knows = knows;
        if (knows && from.equals(phone.untold())) phone.untold(null);
        if (arrived) finish();
    }

    private void finish() {
        String home = to() + "/";
        clear();
        phone.close();
        phone.open(home);
    }

    /** Ends what is under way: the person stopped it, or one of the two pages is gone. */
    void stop() {
        if (at == null && asked == null) return;
        if (asked != null) phone.windows(false);
        clear();
        phone.close();
        phone.tell(ENDED);
    }

    private void clear() {
        phone.forget(lapse);
        phone.forget(finish);
        phone.forget(slow);
        asked = null;
        at = null;
        making = false;
        heard = false;
        alone = false;
        arrived = false;
        done = false;
        knows = false;
    }
}
