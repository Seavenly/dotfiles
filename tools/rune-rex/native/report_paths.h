#ifndef RUNE_REX_REPORT_PATHS_H
#define RUNE_REX_REPORT_PATHS_H

#include <stdbool.h>
#include <stddef.h>
#include <string.h>

static int report_hex(unsigned char byte) {
    if (byte >= '0' && byte <= '9') return byte - '0';
    if (byte >= 'a' && byte <= 'f') return byte - 'a' + 10;
    if (byte >= 'A' && byte <= 'F') return byte - 'A' + 10;
    return -1;
}

// The caller checks the loopback origin and supplies the verified report ID.
// Validate percent-encoded segments before the server decodes the path.
static bool report_html_path(const char *path, const char *report) {
    static const char prefix[] = "/reports/";
    if (!path || !report || strlen(report) != 48 || strlen(path) > 8192 ||
        strncmp(path, prefix, sizeof(prefix) - 1) != 0) return false;
    const char *segment = path + sizeof(prefix) - 1;
    if (strncmp(segment, report, 48) != 0 || segment[48] != '/') return false;
    segment += 49;

    for (;;) {
        size_t bytes = 0, dots = 0, extensionLength = 0;
        bool hasDot = false;
        unsigned char extension[4];
        while (*segment && *segment != '/') {
            unsigned char byte = (unsigned char)*segment++;
            if (byte == '%') {
                if (!segment[0] || !segment[1]) return false;
                int high = report_hex((unsigned char)segment[0]);
                int low = report_hex((unsigned char)segment[1]);
                if (high < 0 || low < 0) return false;
                byte = (unsigned char)(16 * high + low);
                segment += 2;
            }
            if (byte < 32 || byte == 127 || byte == '/' || byte == '\\') return false;
            bytes++;
            if (byte == '.') {
                hasDot = true;
                dots++;
                extensionLength = 0;
            } else if (hasDot) {
                if (extensionLength < sizeof(extension)) {
                    extension[extensionLength] = byte >= 'A' && byte <= 'Z' ? byte + ('a' - 'A') : byte;
                }
                extensionLength++;
            }
        }
        if (!bytes || (bytes == dots && bytes <= 2)) return false;
        if (!*segment) {
            return hasDot && ((extensionLength == 4 && memcmp(extension, "html", 4) == 0) ||
                              (extensionLength == 3 && memcmp(extension, "htm", 3) == 0));
        }
        segment++;
    }
}

#endif
