#import "Replay.h"
#import <XCTest/XCTest.h>
#import <UIKit/UIKit.h>
#import <TargetConditionals.h>

#if !TARGET_OS_SIMULATOR
#error Simulator only
#endif

@interface NSObject (SmokeSynthesis)
- (instancetype)initForTouchAtPoint:(CGPoint)point offset:(NSTimeInterval)offset;
- (void)moveToPoint:(CGPoint)point atOffset:(NSTimeInterval)offset;
- (void)liftUpAtOffset:(NSTimeInterval)offset;
- (instancetype)initWithName:(NSString *)name interfaceOrientation:(UIInterfaceOrientation)orientation;
- (void)addPointerEventPath:(id)path;
- (UIInterfaceOrientation)interfaceOrientation;
- (id)eventSynthesizer;
- (void)synthesizeEvent:(id)event completion:(void (^)(BOOL, NSError *))completion;
@end

static CGPoint position(NSArray<NSNumber *> *sample, CGRect frame) {
    return CGPointMake(frame.origin.x + frame.size.width * sample[1].doubleValue,
                       frame.origin.y + frame.size.height * sample[2].doubleValue);
}

void ReplayTouches(id app, NSArray<NSArray<NSArray<NSNumber *> *> *> *contacts, CGRect frame,
                   void (^completion)(NSError *)) {
    Class eventClass = NSClassFromString(@"XCSynthesizedEventRecord");
    Class pathClass = NSClassFromString(@"XCPointerEventPath");
    id device = [XCUIDevice sharedDevice];
    if (!eventClass || !pathClass || ![device respondsToSelector:@selector(eventSynthesizer)] ||
        ![app respondsToSelector:@selector(interfaceOrientation)]) {
        completion([NSError errorWithDomain:@"SimulatorSmoke" code:1
                                 userInfo:@{NSLocalizedDescriptionKey:@"XCTest event synthesis unavailable"}]);
        return;
    }
    id synth = [device eventSynthesizer];
    if (![synth respondsToSelector:@selector(synthesizeEvent:completion:)]) {
        completion([NSError errorWithDomain:@"SimulatorSmoke" code:2
                                 userInfo:@{NSLocalizedDescriptionKey:@"XCTest event synthesis unavailable"}]);
        return;
    }
    id event = [[eventClass alloc] initWithName:@"Canvas replay" interfaceOrientation:[app interfaceOrientation]];
    for (NSArray<NSArray<NSNumber *> *> *contact in contacts) {
        id path = [[pathClass alloc] initForTouchAtPoint:position(contact.firstObject, frame)
                                                offset:contact.firstObject[0].doubleValue];
        for (NSUInteger i = 1; i < contact.count; i++)
            [path moveToPoint:position(contact[i], frame) atOffset:contact[i][0].doubleValue];
        [path liftUpAtOffset:contact.lastObject[0].doubleValue + 0.025];
        [event addPointerEventPath:path];
    }
    [synth synthesizeEvent:event completion:^(BOOL success, NSError *error) {
        completion(success ? nil : (error ?: [NSError errorWithDomain:@"SimulatorSmoke" code:3 userInfo:nil]));
    }];
}
