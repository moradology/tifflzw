// Generate one raw compressed TIFF segment per case. Read it back through
// libtiff as well, so the expected samples never come from the Rust decoder.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <tiffio.h>

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); exit(1); } } while (0)

static void generate(const char *name, int w, int h, int tiled, int noisy) {
    const int n = w*h;
    uint8_t *src = malloc(n), *buf = malloc(n*2+256);
    CHECK(src && buf);
    uint32_t state = 123;
    for (int i=0; i<n; ++i) {
        state = state * 1664525u + 1013904223u;
        src[i] = noisy ? (uint8_t)(state >> 24) : (uint8_t)((i / 71) % 5);
    }
    TIFF *t = TIFFOpen("input.tif", "w");
    CHECK(t);
    CHECK(TIFFSetField(t, TIFFTAG_IMAGEWIDTH, w));
    CHECK(TIFFSetField(t, TIFFTAG_IMAGELENGTH, h));
    CHECK(TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 8));
    CHECK(TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1));
    CHECK(TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK));
    CHECK(TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_LZW));
    if (tiled) {
        CHECK(TIFFSetField(t, TIFFTAG_TILEWIDTH, w));
        CHECK(TIFFSetField(t, TIFFTAG_TILELENGTH, h));
        CHECK(TIFFWriteEncodedTile(t, 0, src, n) == n);
    } else {
        CHECK(TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, 8));
        for (int y=0; y<h; ++y) CHECK(TIFFWriteScanline(t, src+y*w, y, 0) == 1);
    }
    TIFFClose(t);
    t = TIFFOpen("input.tif", "r");
    CHECK(t);
    int last = tiled ? 0 : (h-1)/8;
    int off = last*8*w;
    int len = tiled ? TIFFReadEncodedTile(t, 0, buf, n*2+256) : TIFFReadEncodedStrip(t, last, buf, n*2+256);
    CHECK(len == n-off && !memcmp(buf, src+off, len));
    int size = tiled ? TIFFReadRawTile(t, 0, buf, n*2+256) : TIFFReadRawStrip(t, last, buf, n*2+256);
    CHECK(size > 0 && size <= n*2+256);
    FILE *f = fopen(name, "wb");
    CHECK(f && fwrite(buf, 1, size, f) == (size_t)size && fclose(f) == 0);
    TIFFClose(t);
    free(buf);
    free(src);
}

int main(void) {
    generate("widths.lzw", 128, 64, 1, 1);
    generate("runs.lzw", 1024, 8, 0, 0);
    generate("tail.lzw", 17, 9, 0, 1);
}
