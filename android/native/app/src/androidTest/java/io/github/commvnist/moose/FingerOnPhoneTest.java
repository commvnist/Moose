package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import android.content.Context;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.BiConsumer;
import java.util.function.Consumer;
import org.junit.Test;
import org.junit.runner.RunWith;

/**
 * The lock by fingerprint on a phone or an emulator, in this order, with the
 * finger shown to it meanwhile (`adb emu finger touch 1`): `makes`, `opens`,
 * and after another finger was enrolled `goneOnceFingersChanged`
 * (android/README.md).
 */
@RunWith(AndroidJUnit4.class)
public class FingerOnPhoneTest {
    private static final String ORIGIN = "https://chat.example";

    private final Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
    private final Path sealed = context.getFilesDir().toPath().resolve("finger-sealed");
    private final Path opened = context.getFilesDir().toPath().resolve("finger-opened");

    private static FingerBridge.Answer ask(BiConsumer<FingerPhone, Consumer<FingerBridge.Answer>> call) throws Exception {
        BlockingQueue<FingerBridge.Answer> answers = new ArrayBlockingQueue<>(1);
        try (ActivityScenario<MainActivity> scenario = ActivityScenario.launch(MainActivity.class)) {
            scenario.onActivity(activity -> call.accept(new FingerPhone(activity), answers::add));
            return answers.poll(60, TimeUnit.SECONDS);
        }
    }

    @Test
    public void makes() throws Exception {
        FingerBridge.Answer answer = ask((phone, done) -> phone.make(ORIGIN, done));
        assertNull(answer.error());
        Files.write(sealed, answer.sealed());
        Files.write(opened, answer.opened());
    }

    @Test
    public void opens() throws Exception {
        byte[] blob = Files.readAllBytes(sealed);
        assertEquals(FingerBridge.CHANGED, ask((phone, done) -> phone.open("https://b.example", blob, done)).error());
        FingerBridge.Answer answer = ask((phone, done) -> phone.open(ORIGIN, blob, done));
        assertNull(answer.error());
        assertArrayEquals(Files.readAllBytes(opened), answer.opened());
    }

    @Test
    public void goneOnceFingersChanged() throws Exception {
        byte[] blob = Files.readAllBytes(sealed);
        assertEquals(FingerBridge.CHANGED, ask((phone, done) -> phone.open(ORIGIN, blob, done)).error());
    }
}
