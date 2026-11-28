/*
 * Support for linking Knot DNS's qp-trie (third_party/knot,
 * src/contrib/qp-trie/trie.c) into the DNS-shaped key suite's benchmark
 * binaries. Written against Knot's public headers only.
 *
 * The lookups the harnesses time call Knot's own `trie_*` functions directly;
 * nothing in this file is on a timed path.
 */
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

#include "libknot/mm_ctx.h"

/*
 * `contrib/string.c` defines this beside helpers that need GnuTLS headers.
 * The two allocator files call it on their zeroing paths only, so it is
 * defined here and `string.c` is left out of the build.
 */
void *memzero(void *s, size_t n)
{
	volatile unsigned char *p = s;
	while (n-- > 0) {
		*p++ = 0;
	}
	return s;
}

/*
 * A `knot_mm_t` that records the bytes each live allocation requested. Knot's
 * free callback is given neither a context nor a size, so the size sits in a
 * header in front of the block and the totals are process-global. The header
 * is not counted. Used by the memory census only.
 */
#define EXP_HDR 16

static size_t exp_live_bytes;
static size_t exp_live_allocs;

static void *exp_alloc(void *ctx, size_t len)
{
	(void)ctx;
	size_t *h = malloc(len + EXP_HDR);
	if (h == NULL) {
		return NULL;
	}
	h[0] = len;
	exp_live_bytes += len;
	exp_live_allocs += 1;
	return (unsigned char *)h + EXP_HDR;
}

static void exp_free(void *p)
{
	if (p == NULL) {
		return;
	}
	size_t *h = (size_t *)((unsigned char *)p - EXP_HDR);
	exp_live_bytes -= h[0];
	exp_live_allocs -= 1;
	free(h);
}

static knot_mm_t exp_mm = { .ctx = &exp_mm, .alloc = exp_alloc, .free = exp_free };

knot_mm_t *exp_knot_counting_mm(void) { return &exp_mm; }
size_t exp_knot_live_bytes(void) { return exp_live_bytes; }
size_t exp_knot_live_allocs(void) { return exp_live_allocs; }
