#pragma once

#include <stdbool.h>
#include <stdint.h>

typedef struct {
    int64_t memory_available;
    int64_t memory_total;
    int64_t disk_available;
    int64_t disk_total;
    uint64_t uptime;
    int32_t offset;
    int32_t battery;
    uint8_t charging;
} StatusReading;

void status_display_launch(const char *documents);
void status_display_read_metrics(StatusReading *reading);

// GPUI iOS host functions at the revision pinned in Cargo.toml.
void *gpui_ios_get_window(void);
void *gpui_ios_view_controller(void *window);
bool gpui_ios_request_frame(void *window);
void gpui_ios_set_frame_waker(void *window, void (*waker)(void *), void *context);
void gpui_ios_will_enter_foreground(void *app);
void gpui_ios_did_become_active(void *app);
void gpui_ios_will_resign_active(void *app);
void gpui_ios_did_enter_background(void *app);
void gpui_ios_will_terminate(void *app);
