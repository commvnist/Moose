package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.io.File;
import java.nio.file.Files;
import org.junit.Test;

public class RoomTest {
    private static final long MB = Room.MB;
    private static final long GB = 1000 * MB;
    /** A phone whose limit is 2 GiB, and one of 10 GB, whose limit is 1 GB. */
    private static final long PHONE = 128 * GB;
    private static final long SMALL = 10 * GB;

    private static Room phone(long free, long used) {
        return new Room(free, PHONE, used);
    }

    private static Room small(long free, long used) {
        return new Room(free, SMALL, used);
    }

    @Test
    public void theLimitIsATenthOfTheDiskAndAtMostTwoGigabytes() {
        assertEquals(GB, small(0, 0).limit());
        assertEquals(2048L * 1024 * 1024, phone(0, 0).limit());
    }

    @Test
    public void theStorageGoesFromHalfOfWhatIsMissing() {
        assertTrue(small(800 * MB, 100 * MB).deletes());
        assertFalse(small(800 * MB, 100 * MB - 1).deletes());
        assertFalse(small(GB, 100 * MB).deletes());
        assertTrue(small(GB - 1, 100 * MB).deletes());
    }

    @Test
    public void theAppStopsBeforeTheStorageWouldGo() {
        for (long used : new long[] { 0, MB, 100 * MB, GB }) {
            assertTrue(phone(phone(0, 0).limit() + Room.STOP - 1, used).within(Room.STOP));
            assertFalse(phone(phone(0, 0).limit() + Room.STOP, used).within(Room.STOP));
        }
        for (long free = 0; free < 3 * GB; free += 7 * MB) {
            for (long used = 0; used < 2 * GB; used += 13 * MB) {
                Room room = phone(free, used);
                if (room.deletes()) assertTrue(free + " free, " + used + " stored", room.within(Room.STOP));
                if (room.within(Room.STOP)) assertTrue(room.within(Room.GO));
                if (room.within(Room.GO)) assertTrue(room.within(Room.WARN));
                if (room.within(Room.WARN)) assertTrue(room.near(Room.LEAVE));
            }
        }
    }

    @Test
    public void aSmallHistoryFarBelowTheLimitShutsNobodyOut() {
        // 1100 MB are missing; what is stored would have to be 550.
        assertFalse(phone(phone(0, 0).limit() - 1100 * MB, 300 * MB).within(Room.STOP));
        assertTrue(phone(phone(0, 0).limit() - 1100 * MB, 500 * MB).within(Room.STOP));
    }

    @Test
    public void theAppWarnsBeforeMoreThatIsStoredStopsIt() {
        long limit = phone(0, 0).limit();
        for (long missing = 0; missing < 1500 * MB; missing += 10 * MB) {
            long stops = 0;
            while (!phone(limit - missing, stops).within(Room.STOP)) stops += MB;
            if (stops > 0) assertTrue(missing + " missing", phone(limit - missing, Math.max(0, stops - 75 * MB)).within(Room.WARN));
        }
    }

    @Test
    public void onceStoppedTheAppRunsOnlyWithRoomForItself() {
        for (long used : new long[] { 0, 20 * MB, 300 * MB }) {
            for (long free = 0; free < 3 * GB; free += 7 * MB) {
                if (!phone(free, used).within(Room.GO)) assertFalse(phone(free - 30 * MB, used + 30 * MB).within(Room.STOP));
            }
        }
    }

    @Test
    public void whatIsStoredIsSaidToBeThereOnlyIfItIs() {
        assertEquals(Room.Kept.UNKNOWN, Room.kept(300 * MB, 0));
        assertEquals(Room.Kept.YES, Room.kept(300 * MB, 300 * MB));
        assertEquals(Room.Kept.YES, Room.kept(400 * MB, 300 * MB));
        assertEquals(Room.Kept.UNKNOWN, Room.kept(100 * MB, 300 * MB));
        assertEquals(Room.Kept.NO, Room.kept(MB, 300 * MB));
        assertEquals(Room.Kept.NO, Room.kept(0, 2 * MB));
    }

    @Test
    public void whatIsAskedForIsEnoughAndLittleMore() {
        for (long free = 0; free < 3 * GB; free += 11 * MB) {
            for (long used : new long[] { 0, 50 * MB, 400 * MB, 2 * GB }) {
                Room room = phone(free, used);
                if (!room.within(Room.GO)) continue;
                long asked = room.toFree(Room.GO);
                assertFalse(phone(free + asked, used).within(Room.GO));
                assertTrue(asked <= 2 * (used + used / 4 + 20 * MB + (Room.GO - Room.STOP) / 4) + Room.GO + 1);
            }
        }
    }

    @Test
    public void aWarningClosedStaysAwayUntilThereIsLess() {
        for (long free = 60 * MB; free < 3 * GB; free += 11 * MB) {
            Room room = phone(free, 0);
            assertTrue(room.warnAgainBelow() <= free - 50 * MB);
        }
    }

    @Test
    public void amountsAreRoundedUp() {
        assertEquals("10 MB", Room.amount(0));
        assertEquals("10 MB", Room.amount(1));
        assertEquals("420 MB", Room.amount(410 * MB + 1));
        assertEquals("990 MB", Room.amount(990 * MB));
        assertEquals("1 GB", Room.amount(990 * MB + 1));
        assertEquals("1.3 GB", Room.amount(1200 * MB + 1));
        assertEquals("2 GB", Room.amount(2 * GB));
    }

    @Test
    public void allFilesBelowAreCounted() throws Exception {
        File at = Files.createTempDirectory("room").toFile();
        assertEquals(0, Room.size(new File(at, "none")));
        File in = new File(at, "a/b");
        assertTrue(in.mkdirs());
        Files.write(new File(in, "one").toPath(), new byte[1000]);
        Files.write(new File(at, "two").toPath(), new byte[234]);
        assertEquals(1234, Room.size(at));
        for (File file : new File[] { new File(in, "one"), in, in.getParentFile(), new File(at, "two"), at }) assertTrue(file.delete());
    }

    @Test
    public void aPageThatEndsAgainWithinAMinuteIsntStartedAgain() {
        long now = 1_800_000_000_000L;
        assertFalse("never before", Room.againSoon(0, now));
        assertTrue(Room.againSoon(now - 2_000, now));
        assertFalse(Room.againSoon(now - 60_000, now));
        assertFalse("the clock was put back", Room.againSoon(now + 5_000, now));
    }
}
