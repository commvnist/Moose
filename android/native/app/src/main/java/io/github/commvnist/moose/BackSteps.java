package io.github.commvnist.moose;

/**
 * Whether going back is a step within the page that is open: it closes what is
 * on top there, or shows the place from before (web/src/ui/back.ts). Never one
 * to another page, such as the setup page or a link that did its job, whose
 * entries stay in the view's history below it.
 */
final class BackSteps {
    /** The page's own first entry in the history. */
    private int first;
    private int at;
    private boolean loading = true;

    /** Another page takes the place of the one that was open, or the same anew. */
    void loads() {
        loading = true;
    }

    /** The view is at the entry `index` now. */
    void shows(int index) {
        first = loading ? index : Math.min(first, index);
        loading = false;
        at = index;
    }

    boolean can() {
        return !loading && at > first;
    }
}
