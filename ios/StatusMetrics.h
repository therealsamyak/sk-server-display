#pragma once

#include <stdint.h>

typedef struct {
    int64_t memory_available;
    int64_t memory_total;
    int64_t disk_available;
    int64_t disk_total;
    int32_t offset;
    int32_t battery;
    uint8_t charging;
} StatusReading;

StatusReading status_display_read_metrics(void);
