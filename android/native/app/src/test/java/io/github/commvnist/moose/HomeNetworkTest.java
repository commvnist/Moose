package io.github.commvnist.moose;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.net.InetAddress;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import org.junit.Test;

public class HomeNetworkTest {
    private static boolean limited(String own, int length, String address) throws Exception {
        return HomeNetwork.isLimited(InetAddress.getByName(own), length, InetAddress.getByName(address));
    }

    @Test
    public void aPageThatOpensAfterTheWindowIsGoneIsLeftAlone() throws Exception {
        ExecutorService finds = HomeNetwork.finder();
        CountDownLatch looked = new CountDownLatch(1);
        finds.execute(looked::countDown);
        assertTrue(looked.await(5, TimeUnit.SECONDS));
        finds.shutdownNow();
        AtomicBoolean after = new AtomicBoolean();
        finds.execute(() -> after.set(true));
        assertTrue(finds.awaitTermination(5, TimeUnit.SECONDS));
        assertFalse(after.get());
    }

    @Test
    public void whatIsInThePhonesOwnPrivateSubnetIsLimited() throws Exception {
        assertTrue(limited("192.168.1.20", 24, "192.168.1.5"));
        assertTrue(limited("10.0.2.16", 24, "10.0.2.2"));
        assertTrue(limited("172.16.5.9", 20, "172.16.15.254"));
        assertTrue(limited("169.254.3.4", 16, "169.254.200.1"));
        assertTrue(limited("fd12:3456::7", 64, "fd12:3456::1"));
        assertTrue(limited("2001:db8:1:2::7", 64, "2001:db8:1:2::1"));
        assertTrue(limited("10.8.0.2", 24, "10.8.0.1"));
    }

    @Test
    public void whatIsBeyondItIsNot() throws Exception {
        assertFalse(limited("192.168.1.20", 24, "192.168.2.5"));
        assertFalse(limited("172.16.5.9", 20, "172.16.16.1"));
        // A VPN that gives the phone one address, as Tailscale does.
        assertFalse(limited("100.101.102.103", 32, "100.64.0.5"));
        assertFalse(limited("fd7a:115c:a1e0::1", 128, "fd7a:115c:a1e0::5"));
        assertFalse(limited("93.184.216.30", 24, "93.184.216.34"));
        assertFalse(limited("192.168.1.20", 24, "fd12:3456::1"));
        assertFalse(limited("192.168.1.20", 24, "127.0.0.1"));
    }
}
