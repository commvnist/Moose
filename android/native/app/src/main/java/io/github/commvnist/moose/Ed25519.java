package io.github.commvnist.moose;

import java.math.BigInteger;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Arrays;

/**
 * Checks Ed25519 signatures (RFC 8032, 5.1.7), as Android 8 to 15 have none
 * that takes a key from outside: only ones made in the phone's own key store.
 * It handles nothing secret, so it needn't take the same time for each. For
 * the release list alone (Releases.java). It makes the check that OpenSSL and
 * ssh-keygen make for the desktop app and servers, without the factor 8, and
 * takes nothing they refuse: S below the order, R and the key as the one way
 * to write a point of the curve, and besides no key of small order, under
 * which one signature would do for many messages.
 */
final class Ed25519 {
    private static final BigInteger P = BigInteger.ONE.shiftLeft(255).subtract(BigInteger.valueOf(19));
    /** The order of the base point. */
    private static final BigInteger L = BigInteger.ONE.shiftLeft(252).add(new BigInteger("27742317777372353535851937790883648493"));
    private static final BigInteger D = mod(BigInteger.valueOf(-121665).multiply(BigInteger.valueOf(121666).modInverse(P)));
    /** A square root of -1. */
    private static final BigInteger I = BigInteger.valueOf(2).modPow(P.subtract(BigInteger.ONE).shiftRight(2), P);
    private static final Point BASE = new Point(
            new BigInteger("15112221349535400772501151409588531511454012693041857206046113283949847762202"),
            new BigInteger("46316835694926478169428394003475163141307993866256225615783033603165251855960"), BigInteger.ONE);

    /** x = X/Z and y = Y/Z. */
    private record Point(BigInteger x, BigInteger y, BigInteger z) {}

    private Ed25519() {}

    /** Whether `signature` is one of `message` by the key `key`. */
    static boolean signed(byte[] key, byte[] message, byte[] signature) {
        if (key.length != 32 || signature.length != 64) return false;
        Point signer = point(key);
        BigInteger s = number(Arrays.copyOfRange(signature, 32, 64));
        if (signer == null || small(signer) || s.compareTo(L) >= 0) return false;
        byte[] r = Arrays.copyOf(signature, 32);
        BigInteger k = number(sha512(r, key, message)).mod(L);
        // S·B = R + k·A, so that S·B + k·(-A) is R; compared as written, any other way to write R fails.
        Point back = new Point(mod(signer.x.negate()), signer.y, signer.z);
        return Arrays.equals(bytes(add(times(BASE, s), times(back, k))), r);
    }

    /** Whether eight times the point is nothing. */
    private static boolean small(Point point) {
        Point eight = times(point, BigInteger.valueOf(8));
        return eight.x.signum() == 0 && eight.y.equals(eight.z);
    }

    private static byte[] sha512(byte[]... parts) {
        try {
            MessageDigest digest = MessageDigest.getInstance("SHA-512");
            for (byte[] part : parts) digest.update(part);
            return digest.digest();
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }

    private static BigInteger mod(BigInteger number) {
        return number.mod(P);
    }

    /** Bytes with the lowest first, as a number. */
    private static BigInteger number(byte[] bytes) {
        byte[] turned = new byte[bytes.length];
        for (int i = 0; i < bytes.length; i++) turned[i] = bytes[bytes.length - 1 - i];
        return new BigInteger(1, turned);
    }

    /** The point `bytes` stand for (5.1.3), or null. */
    private static Point point(byte[] bytes) {
        BigInteger number = number(bytes);
        boolean odd = number.testBit(255);
        BigInteger y = number.clearBit(255);
        if (y.compareTo(P) >= 0) return null;
        BigInteger square = mod(y.multiply(y));
        // x² = (y² - 1) / (d·y² + 1)
        BigInteger want = mod(square.subtract(BigInteger.ONE).multiply(D.multiply(square).add(BigInteger.ONE).modInverse(P)));
        BigInteger x = want.modPow(P.add(BigInteger.valueOf(3)).shiftRight(3), P);
        if (!mod(x.multiply(x)).equals(want)) x = mod(x.multiply(I));
        if (!mod(x.multiply(x)).equals(want)) return null;
        if (x.signum() == 0 && odd) return null;
        return new Point(x.testBit(0) == odd ? x : P.subtract(x), y, BigInteger.ONE);
    }

    private static byte[] bytes(Point point) {
        BigInteger over = point.z.modInverse(P);
        BigInteger number = mod(point.y.multiply(over));
        if (mod(point.x.multiply(over)).testBit(0)) number = number.setBit(255);
        byte[] bytes = new byte[32];
        for (int i = 0; i < 32; i++) bytes[i] = number.shiftRight(8 * i).byteValue();
        return bytes;
    }

    /** The sum of any two, also of one with itself: this curve's one rule has no exceptions. */
    private static Point add(Point a, Point b) {
        BigInteger z = mod(a.z.multiply(b.z));
        BigInteger zz = mod(z.multiply(z));
        BigInteger x = mod(a.x.multiply(b.x));
        BigInteger y = mod(a.y.multiply(b.y));
        BigInteger e = mod(D.multiply(x).multiply(y));
        BigInteger f = zz.subtract(e);
        BigInteger g = zz.add(e);
        BigInteger crossed = a.x.add(a.y).multiply(b.x.add(b.y)).subtract(x).subtract(y);
        return new Point(mod(mod(z.multiply(f)).multiply(crossed)), mod(mod(z.multiply(g)).multiply(y.add(x))), mod(f.multiply(g)));
    }

    private static Point times(Point point, BigInteger by) {
        Point sum = new Point(BigInteger.ZERO, BigInteger.ONE, BigInteger.ONE);
        for (int i = by.bitLength() - 1; i >= 0; i--) {
            sum = add(sum, sum);
            if (by.testBit(i)) sum = add(sum, point);
        }
        return sum;
    }
}
