package io.github.commvnist.moose;

import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.appcompat.app.AppCompatActivity;
import java.util.ArrayDeque;
import java.util.Queue;

/**
 * Has Android ask the person for permissions, one question after the other:
 * a second one asked meanwhile, Android answers with no by itself.
 */
final class Questions {
    private record Question(String[] permissions, Runnable answered) {}

    private final Queue<Question> open = new ArrayDeque<>();
    private final ActivityResultLauncher<String[]> asks;

    /** Before the activity is started. */
    Questions(AppCompatActivity activity) {
        asks = activity.registerForActivityResult(new ActivityResultContracts.RequestMultiplePermissions(), (given) -> {
            Question asked = open.poll();
            if (asked != null) asked.answered.run();
            next();
        });
    }

    void ask(String[] permissions, Runnable answered) {
        open.add(new Question(permissions, answered));
        if (open.size() == 1) next();
    }

    private void next() {
        if (!open.isEmpty()) asks.launch(open.peek().permissions);
    }
}
