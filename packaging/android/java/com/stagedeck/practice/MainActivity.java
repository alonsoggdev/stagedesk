package com.stagedeck.practice;

import android.app.Activity;
import android.app.NativeActivity;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.view.WindowManager;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * La app está escrita en Rust; esto solo hace lo que Android pide desde Java: elegir un archivo y
 * copiarlo a la carpeta de la app, donde Rust lo recoge.
 */
public class MainActivity extends NativeActivity {
    private static final int PICK = 1;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        if (saved == null) {
            open(getIntent());
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        open(intent);
    }

    /** La llama Rust al pulsar «Importar proyecto». */
    public void pickProject() {
        runOnUiThread(() -> {
            Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            i.setType("*/*");
            startActivityForResult(i, PICK);
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == PICK && result == Activity.RESULT_OK && data != null) {
            copy(data.getData());
        }
    }

    private void open(Intent intent) {
        if (intent != null && Intent.ACTION_VIEW.equals(intent.getAction())) {
            copy(intent.getData());
        }
    }

    private void copy(Uri uri) {
        if (uri == null) {
            return;
        }
        new Thread(() -> {
            File part = new File(getFilesDir(), "inbox.part");
            try (InputStream in = getContentResolver().openInputStream(uri);
                 OutputStream out = new FileOutputStream(part)) {
                byte[] buffer = new byte[1 << 16];
                for (int n = in.read(buffer); n > 0; n = in.read(buffer)) {
                    out.write(buffer, 0, n);
                }
            } catch (IOException | RuntimeException e) {
                part.delete();
                try (OutputStream out = new FileOutputStream(new File(getFilesDir(), "inbox.error"))) {
                    out.write(String.valueOf(e.getMessage()).getBytes("UTF-8"));
                } catch (IOException ignored) {
                    // Sin espacio ni para el aviso.
                }
                return;
            }
            part.renameTo(new File(getFilesDir(), "inbox.stagedeck"));
        }).start();
    }
}
