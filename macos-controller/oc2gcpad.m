// OC2GCPad: exposes Apple GameController framework pads to Overcooked! 2 (Unity 2017 / Mono).
// All functions must be called from the main thread (Unity's script thread on macOS).
#import <Foundation/Foundation.h>
#import <GameController/GameController.h>

#define MAX_PADS 8

enum {
    BTN_A = 1 << 0,      // south
    BTN_B = 1 << 1,      // east
    BTN_X = 1 << 2,      // west
    BTN_Y = 1 << 3,      // north
    BTN_LB = 1 << 4,
    BTN_RB = 1 << 5,
    BTN_BACK = 1 << 6,   // View / Create / Minus
    BTN_START = 1 << 7,  // Menu / Options / Plus
    BTN_L3 = 1 << 8,
    BTN_R3 = 1 << 9,
    BTN_DUP = 1 << 10,
    BTN_DDOWN = 1 << 11,
    BTN_DLEFT = 1 << 12,
    BTN_DRIGHT = 1 << 13,
};

typedef struct {
    GCController *controller; // retained
    int padId;
} Slot;

static Slot gSlots[MAX_PADS];
static int gNextId = 1;
static BOOL gInited = NO;

static int kindFor(GCController *c) {
    NSString *s = [NSString stringWithFormat:@"%@ %@", c.vendorName ?: @"", @""];
    if (@available(macOS 10.15, *)) {
        s = [NSString stringWithFormat:@"%@ %@", c.vendorName ?: @"", c.productCategory ?: @""];
    }
    s = s.lowercaseString;
    if ([s containsString:@"dualsense"] || [s containsString:@"dualshock"] || [s containsString:@"playstation"]) return 1;
    if ([s containsString:@"switch"] || [s containsString:@"nintendo"] || [s containsString:@"joy-con"] || [s containsString:@"pro controller"]) return 2;
    if (@available(macOS 11.0, *)) {
        if ([c.extendedGamepad isKindOfClass:[GCXboxGamepad class]]) return 3;
    }
    if ([s containsString:@"xbox"]) return 3;
    return 0;
}

static void syncSlots(void) {
    NSArray<GCController *> *current = [GCController controllers];
    // Drop slots whose controller disappeared.
    for (int i = 0; i < MAX_PADS; i++) {
        if (gSlots[i].controller && ![current containsObject:gSlots[i].controller]) {
            NSLog(@"[OC2GCPad] pad %d disconnected", gSlots[i].padId);
            [gSlots[i].controller release];
            gSlots[i].controller = nil;
            gSlots[i].padId = 0;
        }
    }
    // Add new controllers that expose an extended gamepad.
    for (GCController *c in current) {
        if (c.extendedGamepad == nil) continue;
        BOOL known = NO;
        for (int i = 0; i < MAX_PADS; i++) {
            if (gSlots[i].controller == c) { known = YES; break; }
        }
        if (known) continue;
        for (int i = 0; i < MAX_PADS; i++) {
            if (gSlots[i].controller == nil) {
                gSlots[i].controller = [c retain];
                gSlots[i].padId = gNextId++;
                NSLog(@"[OC2GCPad] pad %d connected (kind=%d)", gSlots[i].padId, kindFor(c));
                break;
            }
        }
    }
}

int oc2gc_init(void) {
    if (gInited) return 1;
    gInited = YES;
    memset(gSlots, 0, sizeof(gSlots));
    @autoreleasepool {
        if (@available(macOS 11.3, *)) {
            GCController.shouldMonitorBackgroundEvents = NO;
        }
        syncSlots();
        NSLog(@"[OC2GCPad] init ok, %lu controller(s) present", (unsigned long)[GCController controllers].count);
    }
    return 1;
}

// meta: 3 ints per pad  -> padId, kind, buttons
// axes: 6 floats per pad -> lx, ly (up +), rx, ry (up +), lt, rt
// returns number of pads written
int oc2gc_poll(int *meta, float *axes, int maxPads) {
    if (!gInited) return 0;
    int n = 0;
    @autoreleasepool {
        syncSlots();
        for (int i = 0; i < MAX_PADS && n < maxPads; i++) {
            GCController *c = gSlots[i].controller;
            if (!c) continue;
            GCExtendedGamepad *g = c.extendedGamepad;
            if (!g) continue;
            unsigned b = 0;
            if (g.buttonA.pressed) b |= BTN_A;
            if (g.buttonB.pressed) b |= BTN_B;
            if (g.buttonX.pressed) b |= BTN_X;
            if (g.buttonY.pressed) b |= BTN_Y;
            if (g.leftShoulder.pressed) b |= BTN_LB;
            if (g.rightShoulder.pressed) b |= BTN_RB;
            if (@available(macOS 10.15, *)) {
                if (g.buttonOptions && g.buttonOptions.pressed) b |= BTN_BACK;
                if (g.buttonMenu.pressed) b |= BTN_START;
            }
            if (@available(macOS 10.14.1, *)) {
                if (g.leftThumbstickButton && g.leftThumbstickButton.pressed) b |= BTN_L3;
                if (g.rightThumbstickButton && g.rightThumbstickButton.pressed) b |= BTN_R3;
            }
            if (g.dpad.up.pressed) b |= BTN_DUP;
            if (g.dpad.down.pressed) b |= BTN_DDOWN;
            if (g.dpad.left.pressed) b |= BTN_DLEFT;
            if (g.dpad.right.pressed) b |= BTN_DRIGHT;
            meta[n * 3 + 0] = gSlots[i].padId;
            meta[n * 3 + 1] = kindFor(c);
            meta[n * 3 + 2] = (int)b;
            axes[n * 6 + 0] = g.leftThumbstick.xAxis.value;
            axes[n * 6 + 1] = g.leftThumbstick.yAxis.value;
            axes[n * 6 + 2] = g.rightThumbstick.xAxis.value;
            axes[n * 6 + 3] = g.rightThumbstick.yAxis.value;
            axes[n * 6 + 4] = g.leftTrigger.value;
            axes[n * 6 + 5] = g.rightTrigger.value;
            n++;
        }
    }
    return n;
}

// Writes a UTF-8, NUL-terminated display name for the pad. Returns length, 0 if unknown.
int oc2gc_name(int padId, char *buf, int bufLen) {
    if (!gInited || bufLen <= 0) return 0;
    buf[0] = 0;
    @autoreleasepool {
        for (int i = 0; i < MAX_PADS; i++) {
            if (gSlots[i].controller && gSlots[i].padId == padId) {
                NSString *name = gSlots[i].controller.vendorName ?: @"Game Controller";
                const char *u = name.UTF8String;
                strlcpy(buf, u, (size_t)bufLen);
                return (int)strlen(buf);
            }
        }
    }
    return 0;
}
