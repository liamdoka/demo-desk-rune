#import <Vision/Vision.h>
#import <ImageIO/ImageIO.h>

// Both the preview and recognition see the same upright, bounded image. The caller
// owns the input; the callback copies the output before the autorelease pool drains.
typedef void (*Receiver)(void *, const void *, size_t, const void *, size_t, size_t);

static NSArray *words(CGImageRef image, NSError **error) {
    VNRecognizeTextRequest *request = [VNRecognizeTextRequest new];
    request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
    request.usesLanguageCorrection = NO;
    request.recognitionLanguages = @[@"en-US"];
    VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
    if (![handler performRequests:@[request] error:error]) return nil;
    NSMutableArray *result = [NSMutableArray array];
    NSCharacterSet *space = NSCharacterSet.whitespaceAndNewlineCharacterSet;
    for (VNRecognizedTextObservation *hit in request.results) {
        VNRecognizedText *candidate = [hit topCandidates:1].firstObject;
        if (!candidate.string.length) continue;
        NSScanner *scanner = [NSScanner scannerWithString:candidate.string];
        NSString *word;
        while ([scanner scanUpToCharactersFromSet:space intoString:&word]) {
            NSRange range = NSMakeRange(scanner.scanLocation - word.length, word.length);
            VNRectangleObservation *box = [candidate boundingBoxForRange:range error:nil];
            CGRect b = box ? box.boundingBox : hit.boundingBox;
            if (CGRectIsEmpty(b)) b = hit.boundingBox;
            [result addObject:@{@"text":word, @"x":@(b.origin.x), @"w":@(b.size.width),
                                @"y":@(1 - CGRectGetMidY(hit.boundingBox)),
                                @"h":@(hit.boundingBox.size.height)}];
        }
    }
    return result;
}

void dd_recognize(const void *bytes, size_t length, bool recognize, void *context, Receiver receive) {
    @autoreleasepool {
        NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:length freeWhenDone:NO];
        CGImageSourceRef source = CGImageSourceCreateWithData((__bridge CFDataRef)data, NULL);
        if (!source) return;
        NSDictionary *options = @{
            (id)kCGImageSourceCreateThumbnailFromImageAlways:@YES,
            (id)kCGImageSourceCreateThumbnailWithTransform:@YES,
            (id)kCGImageSourceThumbnailMaxPixelSize:@4096
        };
        CGImageRef image = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
        CFRelease(source);
        if (!image) return;
        size_t w = CGImageGetWidth(image), h = CGImageGetHeight(image);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGContextRef canvas = CGBitmapContextCreate(NULL, w, h, 8, w * 4, space,
                                                    kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(space);
        if (canvas) {
            CGRect rect = CGRectMake(0, 0, w, h);
            CGContextSetRGBFillColor(canvas, 1, 1, 1, 1);
            CGContextFillRect(canvas, rect);
            CGContextDrawImage(canvas, rect, image);
            NSError *error = nil;
            NSArray *tokens = recognize ? words(image, &error) : @[];
            NSDictionary *result = tokens ? @{@"words":tokens}
                : @{@"error":error.localizedDescription ?: @"Text recognition failed."};
            NSData *json = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
            if (json) receive(context, json.bytes, json.length, CGBitmapContextGetData(canvas), w, h);
            CGContextRelease(canvas);
        }
        CGImageRelease(image);
    }
}
