import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.Properties;

/**
 * Checks that the key an Android release is to be signed with is there, that
 * its password opens it, and that it is the one releases are signed with
 * (release-certificate). Says what is wrong and exits with 1 otherwise.
 *
 *   java android/scripts/ReleaseKey.java android
 *
 * The key comes from MOOSE_ANDROID_KEY and MOOSE_ANDROID_KEY_PASSWORD, or
 * else from native/signing.properties (MOOSE_ANDROID_SIGNING names another
 * file). With MOOSE_ANDROID_OWN_KEY=1 any key will do. Run by
 * native/app/build.gradle and scripts/release-apps.sh; README.md, "Release
 * builds", says more.
 */
public class ReleaseKey {
    public static void main(String[] args) throws IOException {
        Path android = Path.of(args[0]).toAbsolutePath();
        String key = System.getenv("MOOSE_ANDROID_KEY");
        String password = System.getenv("MOOSE_ANDROID_KEY_PASSWORD");
        if (blank(key)) {
            String other = System.getenv("MOOSE_ANDROID_SIGNING");
            Path file = blank(other) ? android.resolve("native/signing.properties") : Path.of(other);
            // Gradle runs in another folder than whoever set it.
            if (!file.isAbsolute()) fail("MOOSE_ANDROID_SIGNING needs a full path, not " + other + ".");
            Properties signing = new Properties();
            if (Files.isRegularFile(file)) {
                try (InputStream in = Files.newInputStream(file)) {
                    signing.load(in);
                }
            }
            key = signing.getProperty("key");
            password = signing.getProperty("password");
        }
        if (blank(key) || blank(password)) {
            fail("A release build needs the key releases are signed with. Set MOOSE_ANDROID_KEY to its file and "
                + "MOOSE_ANDROID_KEY_PASSWORD to its password, or put them in android/native/signing.properties as key= and "
                + "password= (android/README.md). For a build to try, use assembleDebug.");
        }
        Path file = Path.of(key);
        if (!file.isAbsolute()) fail("The Android key needs its full path, not " + key + ".");
        if (!Files.isRegularFile(file)) fail("There is no Android key at " + key + ".");
        String found = null;
        try (InputStream in = Files.newInputStream(file)) {
            KeyStore store = KeyStore.getInstance("PKCS12");
            store.load(in, password.toCharArray());
            if (!store.isKeyEntry("moose")) fail(key + " holds no key under the alias moose.");
            store.getKey("moose", password.toCharArray());
            byte[] certificate = store.getCertificate("moose").getEncoded();
            found = HexFormat.ofDelimiter(":").withUpperCase().formatHex(MessageDigest.getInstance("SHA-256").digest(certificate));
        } catch (GeneralSecurityException | IOException e) {
            fail("The Android key at " + key + " can't be opened with the password given: " + e.getMessage());
        }
        String kept = Files.readString(android.resolve("release-certificate")).trim();
        if (!kept.equals(found) && !"1".equals(System.getenv("MOOSE_ANDROID_OWN_KEY"))) {
            fail("The Android key at " + key + " isn't the one releases are signed with: its certificate is " + found + ", not " + kept
                + ". No phone would take the app as an update. To sign an app of your own with it, set MOOSE_ANDROID_OWN_KEY=1.");
        }
    }

    private static boolean blank(String text) {
        return text == null || text.isBlank();
    }

    private static void fail(String why) {
        System.err.println(why);
        System.exit(1);
    }
}
