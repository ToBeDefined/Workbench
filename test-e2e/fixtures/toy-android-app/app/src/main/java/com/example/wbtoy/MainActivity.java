package com.example.wbtoy;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.Switch;
import android.widget.TextView;

public class MainActivity extends Activity {
    private static final String PREFS_NAME = "wb_toy_prefs";
    private static final String KEY_TOGGLE = "toggle_persist";

    private String injectBug = "none";
    private Switch toggleView;
    private TextView statusView;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        readInjectBug(getIntent());
        renderMainScreen();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        readInjectBug(intent);
        if (findViewById(R.id.toggle_persist) == null) {
            renderMainScreen();
        }
    }

    private void readInjectBug(Intent intent) {
        String extra = intent != null ? intent.getStringExtra("injectBug") : null;
        injectBug = extra != null ? extra : "none";
    }

    private String statusText(boolean checked) {
        if ("label_wrong".equals(injectBug)) {
            return "STATUS_WRONG_LABEL";
        }
        return checked ? "STATUS_ON" : "STATUS_OFF";
    }

    private void renderMainScreen() {
        final SharedPreferences prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        final boolean initial = prefs.getBoolean(KEY_TOGGLE, false);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        int pad = (int) (32 * getResources().getDisplayMetrics().density);
        root.setPadding(pad, pad, pad, pad);

        TextView title = new TextView(this);
        title.setText("WBSettingsToy");
        title.setTextSize(20f);
        root.addView(title);

        toggleView = new Switch(this);
        toggleView.setId(R.id.toggle_persist);
        toggleView.setText("toggle_persist");
        toggleView.setChecked(initial);
        toggleView.setTag("toggle_persist");
        root.addView(toggleView);

        statusView = new TextView(this);
        statusView.setId(R.id.label_status);
        statusView.setText(statusText(initial));
        statusView.setTag("label_status");
        statusView.setTextSize(16f);
        root.addView(statusView);

        Button goDetail = new Button(this);
        goDetail.setId(R.id.btn_go_detail);
        goDetail.setText("btn_go_detail");
        goDetail.setTag("btn_go_detail");
        goDetail.setContentDescription("btn_go_detail");
        root.addView(goDetail);

        toggleView.setOnCheckedChangeListener((buttonView, isChecked) -> {
            statusView.setText(statusText(isChecked));
            if (!"toggle_not_saved".equals(injectBug)) {
                prefs.edit().putBoolean(KEY_TOGGLE, isChecked).apply();
            }
        });

        goDetail.setOnClickListener(v -> renderDetailScreen());
        setContentView(root);
    }

    private void renderDetailScreen() {
        LinearLayout detailRoot = new LinearLayout(this);
        detailRoot.setOrientation(LinearLayout.VERTICAL);
        int pad = (int) (48 * getResources().getDisplayMetrics().density);
        detailRoot.setPadding(pad, pad, pad, pad);

        TextView ok = new TextView(this);
        ok.setId(R.id.detail_ok);
        ok.setText("DETAIL_OK");
        ok.setContentDescription("DETAIL_OK");
        ok.setTextSize(22f);
        detailRoot.addView(ok);

        setContentView(detailRoot);
    }
}
