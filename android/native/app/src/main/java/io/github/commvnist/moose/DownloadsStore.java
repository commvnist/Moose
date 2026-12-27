package io.github.commvnist.moose;

import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;

/**
 * Saves into Downloads through the system's media store (Android 10 and
 * later), where no permission is needed; each file stays pending, hidden
 * from other apps, until finished. Older versions save into the app's own
 * Downloads folder, which needs no permission either.
 */
final class DownloadsStore implements Saves.Store {
    private final Context context;

    DownloadsStore(Context context) {
        this.context = context.getApplicationContext();
    }

    @Override
    public Saves.Target create(String name, String type) throws IOException {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) return mediaStore(name, type);
        File folder = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS);
        if (folder == null || (!folder.isDirectory() && !folder.mkdirs())) throw new IOException("Downloads aren't available.");
        File file = unused(folder, name);
        OutputStream stream = new FileOutputStream(file);
        return new Saves.Target() {
            @Override
            public OutputStream stream() {
                return stream;
            }

            @Override
            public String finish() throws IOException {
                stream.close();
                return file.getAbsolutePath();
            }

            @Override
            public void abort() {
                try {
                    stream.close();
                } catch (IOException ignored) {
                    // Deleted below either way.
                }
                file.delete();
            }
        };
    }

    private Saves.Target mediaStore(String name, String type) throws IOException {
        ContentResolver resolver = context.getContentResolver();
        ContentValues values = new ContentValues();
        values.put(MediaStore.Downloads.DISPLAY_NAME, name);
        values.put(MediaStore.Downloads.MIME_TYPE, type);
        values.put(MediaStore.Downloads.IS_PENDING, 1);
        Uri uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values);
        if (uri == null) throw new IOException("Downloads aren't available.");
        OutputStream stream = resolver.openOutputStream(uri);
        if (stream == null) {
            resolver.delete(uri, null, null);
            throw new IOException("Downloads aren't available.");
        }
        return new Saves.Target() {
            @Override
            public OutputStream stream() {
                return stream;
            }

            @Override
            public String finish() throws IOException {
                stream.close();
                ContentValues done = new ContentValues();
                done.put(MediaStore.Downloads.IS_PENDING, 0);
                try {
                    resolver.update(uri, done, null, null);
                } catch (RuntimeException e) {
                    // Only here does a file get its real name, and Android gives up after 32 of one name.
                    done.put(MediaStore.Downloads.DISPLAY_NAME, Saves.timed(name));
                    resolver.update(uri, done, null, null);
                }
                // The store may have renamed it to keep names apart.
                try (Cursor cursor = resolver.query(uri, new String[] {MediaStore.Downloads.DISPLAY_NAME}, null, null, null)) {
                    if (cursor != null && cursor.moveToFirst()) return "Downloads/" + cursor.getString(0);
                }
                return "Downloads/" + name;
            }

            @Override
            public void abort() {
                try {
                    stream.close();
                } catch (IOException ignored) {
                    // Deleted below either way.
                }
                resolver.delete(uri, null, null);
            }
        };
    }

    /** `name` in `folder`, or "name (2)" and so on where it is taken. */
    private static File unused(File folder, String name) {
        File file = new File(folder, name);
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String extension = dot > 0 ? name.substring(dot) : "";
        for (int n = 2; file.exists(); n++) file = new File(folder, stem + " (" + n + ")" + extension);
        return file;
    }
}
