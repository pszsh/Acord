#pragma once

#include "driver.h"
#include "tables.h"

enum CdefEdgeFlags {
    CDEF_HAVE_LEFT = 1 << 0,
    CDEF_HAVE_RIGHT = 1 << 1,
    CDEF_HAVE_TOP = 1 << 2,
    CDEF_HAVE_BOTTOM = 1 << 3,
};

static void init_tmp(pixel *buf, int n, const int bitdepth_max) {
    const int fill_type = draw() & 7;
    if (fill_type == 0)
        while (n--)
            *buf++ = draw() & 1;
    else if (fill_type == 1)
        while (n--)
            *buf++ = bitdepth_max - (draw() & 1);
    else
        while (n--)
            *buf++ = draw() & bitdepth_max;
}
