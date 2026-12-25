package io.github.commvnist.moose;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.os.Build;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import java.nio.charset.StandardCharsets;
import java.security.NoSuchAlgorithmException;
import org.junit.Test;
import org.junit.runner.RunWith;

/** That the phone itself checks what ssh-keygen signed, from Android 13 on. */
@RunWith(AndroidJUnit4.class)
public class ReleasesOnPhoneTest {
    /** A key made for this alone, and thrown away. */
    private static final String SIGNERS = "releases@moose namespaces=\"git,moose-release\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILuyH7KITznVgo+kwl+LGafY5/VRv0YoK6TdDCgbFxlk Moose releases\n";
    private static final String SIGNATURE =
            "-----BEGIN SSH SIGNATURE-----\n" +
            "U1NIU0lHAAAAAQAAADMAAAALc3NoLWVkMjU1MTkAAAAgu7IfsohPOdWCj6TCX4sZp9jn9V\n" +
            "G/RigrpN0MKBsXGWQAAAANbW9vc2UtcmVsZWFzZQAAAAAAAAAGc2hhNTEyAAAAUwAAAAtz\n" +
            "c2gtZWQyNTUxOQAAAEConn1dWofkkBr4ygFbhyZnSQ56S0YofRJNyHSKF+pdY1wbqNFrC9\n" +
            "1noevGf8mSB/4zFhPn+1OVdxXwygYg8DQG\n" +
            "-----END SSH SIGNATURE-----\n";

    @Test
    public void aSignatureOfSshKeygenIsChecked() {
        byte[] sums = ("0".repeat(64) + "  RELEASE\n").getBytes(StandardCharsets.UTF_8);
        try {
            assertTrue(Releases.signedBy(SIGNERS, sums, SIGNATURE));
            sums[0] = '1';
            assertFalse(Releases.signedBy(SIGNERS, sums, SIGNATURE));
        } catch (NoSuchAlgorithmException e) {
            assertTrue("not checked on Android " + Build.VERSION.SDK_INT, Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU);
        }
    }
}
