#include <assert.h>
#include "report_paths.h"

#define REPORT "0123456789abcdef0123456789abcdef0123456789abcdef"
#define ROOT "/reports/" REPORT "/"

int main(void) {
    assert(report_html_path(ROOT "index.html", REPORT));
    assert(report_html_path(ROOT "appendix/build%20notes.htm", REPORT));
    assert(report_html_path(ROOT "assets.v2/%E6%97%A5%E6%9C%AC.HTML", REPORT));
    assert(report_html_path(ROOT "details/name%2Ehtml", REPORT));
    assert(!report_html_path(ROOT "appendix/style.css", REPORT));
    assert(!report_html_path(ROOT "details.html/child", REPORT));
    assert(!report_html_path(ROOT "details.html/", REPORT));
    assert(!report_html_path(ROOT "%2E/index.html", REPORT));
    assert(!report_html_path(ROOT "a/../index.html", REPORT));
    assert(!report_html_path(ROOT "%2e%2E/index.html", REPORT));
    assert(!report_html_path(ROOT "a%2Fb/index.html", REPORT));
    assert(!report_html_path(ROOT "a%5Cb.html", REPORT));
    assert(!report_html_path(ROOT "a%00b.html", REPORT));
    assert(!report_html_path(ROOT "a%0ab.html", REPORT));
    assert(!report_html_path(ROOT "a%X1b.html", REPORT));
    assert(!report_html_path(ROOT "a.html%", REPORT));
    assert(!report_html_path(ROOT "/details.html", REPORT));
    assert(!report_html_path("/reports/1123456789abcdef0123456789abcdef0123456789abcdef/index.html", REPORT));
    assert(!report_html_path("/reports/" REPORT "x/index.html", REPORT));
    assert(!report_html_path("/reports/", REPORT));
    assert(!report_html_path("/index.html", REPORT));
    return 0;
}
