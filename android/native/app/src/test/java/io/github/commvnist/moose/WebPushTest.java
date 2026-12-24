package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertThrows;

import java.io.ByteArrayOutputStream;
import java.math.BigInteger;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.spec.ECPoint;
import java.security.spec.ECPrivateKeySpec;
import java.security.spec.ECPublicKeySpec;
import java.util.Arrays;
import java.util.Base64;
import javax.crypto.Cipher;
import javax.crypto.KeyAgreement;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;
import org.junit.Test;

/** Opening a push (RFC 8291). */
public class WebPushTest {
    /** Section 5 of the RFC. */
    private static final WebPush RECEIVER = new WebPush(
            "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94",
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg");
    private static final String SENDER_SECRET = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
    private static final String SENDER = "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
    private static final String BODY = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

    private static byte[] bytes(String text) {
        return Base64.getUrlDecoder().decode(text);
    }

    /** `text` as a home seals it to `to`, `padded` as it stands in the record. */
    static byte[] seal(WebPush to, byte[] padded) throws Exception {
        KeyFactory keys = KeyFactory.getInstance("EC");
        byte[] open = bytes(to.p256dh());
        ECPoint point = new ECPoint(new BigInteger(1, Arrays.copyOfRange(open, 1, 33)), new BigInteger(1, Arrays.copyOfRange(open, 33, 65)));
        KeyAgreement agreement = KeyAgreement.getInstance("ECDH");
        agreement.init(keys.generatePrivate(new ECPrivateKeySpec(new BigInteger(1, bytes(SENDER_SECRET)), WebPush.curve())));
        agreement.doPhase(keys.generatePublic(new ECPublicKeySpec(point, WebPush.curve())), true);
        ByteArrayOutputStream info = new ByteArrayOutputStream();
        info.write("WebPush: info\0".getBytes(StandardCharsets.US_ASCII));
        info.write(open);
        info.write(bytes(SENDER));
        byte[] ikm = WebPush.hkdf(bytes(to.auth()), agreement.generateSecret(), info.toByteArray(), 32);
        byte[] salt = new byte[16];
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE,
                new SecretKeySpec(WebPush.hkdf(salt, ikm, "Content-Encoding: aes128gcm\0".getBytes(StandardCharsets.US_ASCII), 16), "AES"),
                new GCMParameterSpec(128, WebPush.hkdf(salt, ikm, "Content-Encoding: nonce\0".getBytes(StandardCharsets.US_ASCII), 12)));
        byte[] sealed = cipher.doFinal(padded);
        return ByteBuffer.allocate(86 + sealed.length).put(salt).putInt(4096).put((byte) 65).put(bytes(SENDER)).put(sealed).array();
    }

    static byte[] seal(WebPush to, String text) throws Exception {
        return seal(to, (text + "\u0002").getBytes(StandardCharsets.UTF_8));
    }

    @Test
    public void opensTheExampleOfRfc8291() throws Exception {
        assertEquals("When I grow up, I want to be a watermelon", new String(RECEIVER.open(bytes(BODY)), StandardCharsets.UTF_8));
    }

    @Test
    public void opensWhatIsSealedToKeysItMadeAndNothingElse() throws Exception {
        for (int i = 0; i < 20; i++) {
            WebPush keys = WebPush.make();
            assertEquals(65, bytes(keys.p256dh()).length);
            assertEquals(32, bytes(keys.secret()).length);
            byte[] body = seal(keys, "hello");
            assertArrayEquals("hello".getBytes(StandardCharsets.UTF_8), keys.open(body));
            assertThrows(GeneralSecurityException.class, () -> WebPush.make().open(body));
        }
    }

    @Test
    public void padsAndRecords() throws Exception {
        assertArrayEquals(new byte[] { 'a' }, RECEIVER.open(seal(RECEIVER, new byte[] { 'a', 2, 0, 0, 0 })));
        // Not the last record, and no mark at all.
        assertThrows(GeneralSecurityException.class, () -> RECEIVER.open(seal(RECEIVER, new byte[] { 'a', 1 })));
        assertThrows(GeneralSecurityException.class, () -> RECEIVER.open(seal(RECEIVER, new byte[] { 0, 0 })));
    }

    @Test
    public void refusesAnythingChanged() {
        byte[] body = bytes(BODY);
        for (int i = 0; i < body.length; i++) {
            // The record size may grow, as it is only a bound.
            if (i >= 16 && i < 19) continue;
            byte[] changed = body.clone();
            changed[i] ^= 1;
            if (i == 19) changed[18] = 0;
            Exception refused = assertThrows("byte " + i, GeneralSecurityException.class, () -> RECEIVER.open(changed));
            // Its own look at the sender's key, whatever Android's would say.
            if (i >= 21 && i < 86) assertEquals("the sender's key is no point of the curve", refused.getMessage());
        }
        for (int length = 0; length < body.length; length++) {
            byte[] cut = Arrays.copyOf(body, length);
            assertThrows("cut to " + length, GeneralSecurityException.class, () -> RECEIVER.open(cut));
        }
        assertThrows(GeneralSecurityException.class, () -> RECEIVER.open(null));
        assertThrows(GeneralSecurityException.class, () -> RECEIVER.open(new byte[5000]));
    }
}
