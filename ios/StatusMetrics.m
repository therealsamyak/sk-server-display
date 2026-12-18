#import <UIKit/UIKit.h>
#import <mach/mach.h>
#import <math.h>
#import <unistd.h>
#import "StatusMetrics.h"

StatusReading status_display_read_metrics(void) {
    StatusReading reading = { .battery = -1 };
    if (![NSThread isMainThread]) {
        return reading;
    }
    UIDevice *device = UIDevice.currentDevice;
    if (!device.batteryMonitoringEnabled) {
        device.batteryMonitoringEnabled = YES;
    }
    NSProcessInfo *process = NSProcessInfo.processInfo;
    float level = device.batteryLevel;
    reading.battery = level < 0 ? -1 : (int32_t)lroundf(level * 100);
    reading.charging = device.batteryState == UIDeviceBatteryStateCharging
        || device.batteryState == UIDeviceBatteryStateFull;
    reading.offset = (int32_t)NSTimeZone.localTimeZone.secondsFromGMT;

    mach_port_t host = mach_host_self();
    vm_statistics64_data_t vm;
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    kern_return_t result = host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&vm, &count);
    mach_port_deallocate(mach_task_self(), host);
    if (result == KERN_SUCCESS) {
        reading.memory_available = ((int64_t)vm.free_count + vm.inactive_count) * getpagesize();
        reading.memory_total = (int64_t)process.physicalMemory;
    }

    NSURL *home = [NSURL fileURLWithPath:NSHomeDirectory() isDirectory:YES];
    NSDictionary *capacity = [home resourceValuesForKeys:@[
        NSURLVolumeAvailableCapacityKey, NSURLVolumeTotalCapacityKey
    ] error:NULL];
    NSNumber *available = capacity[NSURLVolumeAvailableCapacityKey];
    NSNumber *total = capacity[NSURLVolumeTotalCapacityKey];
    if (available && total) {
        reading.disk_available = available.longLongValue;
        reading.disk_total = total.longLongValue;
    }
    return reading;
}
