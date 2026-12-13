#pragma once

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

// Call on the main thread with a valid output pointer.
void status_display_read_metrics(StatusReading *reading);
