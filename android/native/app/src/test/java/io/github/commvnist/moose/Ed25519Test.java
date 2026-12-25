package io.github.commvnist.moose;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.math.BigInteger;
import java.security.InvalidKeyException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.Signature;
import java.security.SignatureException;
import java.security.spec.InvalidKeySpecException;
import java.security.spec.X509EncodedKeySpec;
import java.util.Arrays;
import java.util.Random;

import org.junit.Test;

public class Ed25519Test {
    private static byte[] hex(String hex) {
        byte[] bytes = new byte[hex.length() / 2];
        for (int i = 0; i < bytes.length; i++) bytes[i] = (byte) Integer.parseInt(hex.substring(2 * i, 2 * i + 2), 16);
        return bytes;
    }

    /** RFC 8032, 7.1: tests 1 and 2. */
    @Test
    public void theStandardSOwnExamplesAreRight() {
        assertTrue(Ed25519.signed(hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"), hex(""),
                hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")));
        assertTrue(Ed25519.signed(hex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"), hex("72"),
                hex("92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00")));
    }

    /** Java's own signs, and says what of it is still right once a bit was turned. */
    @Test
    public void itAgreesWithJavaS() throws Exception {
        Random random = new Random(1);
        KeyPairGenerator pairs = KeyPairGenerator.getInstance("Ed25519");
        for (int round = 0; round < 60; round++) {
            KeyPair pair = pairs.generateKeyPair();
            byte[] whole = pair.getPublic().getEncoded();
            byte[] key = Arrays.copyOfRange(whole, whole.length - 32, whole.length);
            byte[] message = new byte[random.nextInt(200) + 1];
            random.nextBytes(message);
            Signature signer = Signature.getInstance("Ed25519");
            signer.initSign(pair.getPrivate());
            signer.update(message);
            byte[] signature = signer.sign();
            assertTrue(Ed25519.signed(key, message, signature));
            for (byte[] each : new byte[][] { key, message, signature }) {
                int bit = random.nextInt(each.length * 8);
                each[bit / 8] ^= (byte) (1 << bit % 8);
                assertFalse("round " + round, Ed25519.signed(key, message, signature));
                assertFalse("round " + round, javaS(key, message, signature));
                each[bit / 8] ^= (byte) (1 << bit % 8);
            }
            assertTrue(javaS(key, message, signature));
        }
    }

    /** What Java's own says of it; a key or signature it can't read is none. */
    private static boolean javaS(byte[] key, byte[] message, byte[] signature) throws Exception {
        byte[] whole = Arrays.copyOf(hex("302a300506032b6570032100"), 44);
        System.arraycopy(key, 0, whole, 12, 32);
        try {
            Signature check = Signature.getInstance("Ed25519");
            check.initVerify(KeyFactory.getInstance("Ed25519").generatePublic(new X509EncodedKeySpec(whole)));
            check.update(message);
            return check.verify(signature);
        } catch (InvalidKeySpecException | InvalidKeyException | SignatureException e) {
            return false;
        }
    }

    /** 5.1.7: a second number for the same signature isn't one, nor is anything of another length or off the curve. */
    @Test
    public void nothingElseCountsAsASignature() {
        byte[] key = hex("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        byte[] good = hex("92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00");
        BigInteger order = BigInteger.ONE.shiftLeft(252).add(new BigInteger("27742317777372353535851937790883648493"));
        byte[] turned = new byte[33];
        for (int i = 0; i < 32; i++) turned[32 - i] = good[32 + i];
        byte[] more = new BigInteger(turned).add(order).toByteArray();
        byte[] second = Arrays.copyOf(good, 64);
        for (int i = 0; i < 32; i++) second[32 + i] = i < more.length ? more[more.length - 1 - i] : 0;
        assertFalse(Ed25519.signed(key, hex("72"), second));
        assertFalse(Ed25519.signed(key, hex("72"), Arrays.copyOf(good, 63)));
        assertFalse(Ed25519.signed(Arrays.copyOf(key, 31), hex("72"), good));
        assertFalse(Ed25519.signed(key, hex("72"), new byte[64]));
        byte[] turnedOver = Arrays.copyOf(good, 64);
        turnedOver[31] ^= (byte) 0x80;
        assertFalse(Ed25519.signed(key, hex("72"), turnedOver));
        byte[] high = new byte[32];
        Arrays.fill(high, (byte) 0xff);
        assertFalse(Ed25519.signed(high, hex("72"), good));
        byte[] off = new byte[32];
        off[0] = 2;
        assertFalse(Ed25519.signed(off, hex("72"), good));
    }

    /**
     * Worked out from the curve for this test: signatures by one key of the
     * letter r, whose S is right for the R each has.
     */
    @Test
    public void onlyTheOneWayToWriteAPointCounts() {
        byte[] key = hex("d31b75952decb152b05cbc414c48eae1a3d05ed279b0c2f792fc88bceae4dc7a");
        assertTrue(Ed25519.signed(key, hex("72"), hex("ef4f62f8479733ad879cfaced3c89a9c39dd4fc795ef2efa1c3eafe4d729a081f9dadef8865bf56179b5563aa7ee62abdc2d94c22053f3078e06bd01dea0a50d")));
        String one = "01" + "00".repeat(31);
        assertTrue("R is the point 0, as it is written", Ed25519.signed(key, hex("72"), hex(one + "5b6e455da406a8d70adf19a901d9f1b5f83a8f3a1ccaf1bf05bcc0bba6c67102")));
        assertFalse("with p added to its y", Ed25519.signed(key, hex("72"), hex("ee" + "ff".repeat(30) + "7f" + "b92c093a0b7a1ac57f14914f9a0aa5a94f2fcebf88ccb3dd3d28b14db004290e")));
        assertFalse("with a sign for x = 0", Ed25519.signed(key, hex("72"), hex("01" + "00".repeat(30) + "80" + "3a3b8a1c864e1e541d27dc85bf71f11b0836e486ae4e978757c4ad5cdc132f0c")));
        assertFalse("with a point of order 8 added to R, right only times 8", Ed25519.signed(key, hex("72"),
                hex("40a4cf5c611d737a2f1c6fcca84d9cabfed80987f186a5a6c57e629bff1af27f3f1adaa919fc1eff62822ef0f4d57929e159750597d19af403b803a3745a0009")));
    }

    /** No one can sign for these keys, so that they are refused shows only here. */
    @Test
    public void aKeyWrittenAnotherWayOrOffTheCurveIsNone() {
        assertNull(Ed25519.point(hex("02" + "00".repeat(31))));
        // y = 3 is on the curve; p + 3 is the same point, and 0 has no sign.
        assertNotNull(Ed25519.point(hex("03" + "00".repeat(31))));
        assertNull(Ed25519.point(hex("f0" + "ff".repeat(30) + "7f")));
        assertNotNull(Ed25519.point(hex("01" + "00".repeat(31))));
        assertNull(Ed25519.point(hex("01" + "00".repeat(30) + "80")));
    }

    /** With the key 0, R = B and S = 1 are right for every message. */
    @Test
    public void aKeyOfSmallOrderSignsNothing() {
        byte[] forged = hex("58" + "66".repeat(31) + "01" + "00".repeat(31));
        for (String key : new String[] {
                "01" + "00".repeat(31), "00".repeat(32), "00".repeat(31) + "80", "ec" + "ff".repeat(30) + "7f",
                "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a", "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac03fa",
                "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05", "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc85",
                "ee" + "ff".repeat(30) + "7f", "01" + "00".repeat(30) + "80" }) {
            for (int message = 0; message < 16; message++) assertFalse(key, Ed25519.signed(hex(key), new byte[] { (byte) message }, forged));
        }
    }
}
