package io.github.commvnist.moose;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Queue;
import java.util.Set;

/**
 * Gives a page the microphone and camera for a call: the page of a server the
 * person has in the app (MediaRequests), what it asked for, and as far as
 * Android allows the app, which asks the person where it hasn't yet.
 * Everything else is refused.
 */
final class Captures {
    /** What a page asks for. */
    interface Request {
        String origin();
        String[] resources();
        void grant(String[] resources);
        void deny();
    }

    interface Phone {
        /** The address of the page in view. */
        String page();
        /** The origins of the servers the person has in the app. */
        Set<String> servers();
        /** Whether Android lets the app use `resource`. */
        boolean allows(String resource);
        /** Has Android ask the person for `resources`, then calls `answered`. */
        void ask(List<String> resources);
        /** Whether Android would ask for `resource` once more. */
        boolean asksAgain(String resource);
        /** Tells the person where to allow `resources`, which Android won't ask for again. */
        void sayWhere(List<String> resources);
    }

    private final Phone phone;
    /** What Android asks about now, first, and what waits for that. */
    private final Queue<Request> open = new ArrayDeque<>();

    Captures(Phone phone) {
        this.phone = phone;
    }

    void asked(Request request) {
        if (!open.isEmpty() && may(request)) open.add(request);
        else decide(request);
    }

    /** Refuses or grants `request`, or has Android ask for what the app lacks. */
    private void decide(Request request) {
        if (!may(request)) {
            request.deny();
            return;
        }
        List<String> lacks = lacks(request);
        if (lacks.isEmpty()) {
            request.grant(request.resources());
            return;
        }
        open.add(request);
        phone.ask(lacks);
    }

    /** The person answered Android, or left the question. */
    void answered() {
        List<Request> waited = new ArrayList<>(open);
        open.clear();
        if (waited.isEmpty()) return;
        Request first = waited.remove(0);
        List<String> lacks = lacks(first);
        List<String> has = new ArrayList<>(Arrays.asList(first.resources()));
        has.removeAll(lacks);
        // With part of what it asked for, the page gets nothing from WebView.
        if (may(first) && !has.isEmpty()) first.grant(has.toArray(new String[0]));
        else first.deny();
        List<String> never = new ArrayList<>(lacks);
        never.removeIf(phone::asksAgain);
        if (!never.isEmpty()) phone.sayWhere(never);
        waited.forEach(this::asked);
    }

    /** The page that asked is gone. */
    void pageStarted() {
        List<Request> gone = new ArrayList<>(open);
        open.clear();
        gone.forEach(Request::deny);
    }

    private boolean may(Request request) {
        return MediaRequests.mayCapture(request.origin(), phone.page(), phone.servers(), request.resources());
    }

    private List<String> lacks(Request request) {
        List<String> lacks = new ArrayList<>(Arrays.asList(request.resources()));
        lacks.removeIf(phone::allows);
        return lacks;
    }
}
