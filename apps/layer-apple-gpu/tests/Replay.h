#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>

NS_ASSUME_NONNULL_BEGIN
void ReplayTouches(id app, NSArray<NSArray<NSArray<NSNumber *> *> *> *contacts, CGRect frame,
                   void (^completion)(NSError * _Nullable));
NS_ASSUME_NONNULL_END
