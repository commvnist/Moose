package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import java.net.InetAddress;
import org.junit.Test;

public class HomeNetworkTest {
    @Test
    public void onlyAddressesOutsideTheInternetArePrivate() throws Exception {
        for (String home : new String[] { "10.0.0.5", "172.16.0.1", "172.31.255.254", "192.168.1.20", "169.254.3.4", "100.64.0.1", "100.127.255.254", "fe80::1", "fd12:3456::1", "fc00::1" }) {
            assertEquals(home, true, HomeNetwork.isPrivate(InetAddress.getByName(home)));
        }
        for (String away : new String[] { "93.184.216.34", "172.15.0.1", "172.32.0.1", "192.169.0.1", "100.63.0.1", "100.128.0.1", "127.0.0.1", "2606:2800:21f:cb07::1", "::1" }) {
            assertEquals(away, false, HomeNetwork.isPrivate(InetAddress.getByName(away)));
        }
    }
}
