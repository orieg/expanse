/*
 * The DNS-shaped key suite's `bind_qp` arm: BIND 9's qp-trie (lib/dns/qp.c)
 * reached through libdns's public API (dns/qp.h). Written against BIND's
 * public headers; the leaf layout below follows the note in dns/qp.h that a
 * caller stores the name in its own node data.
 *
 * BIND's trie holds no key bytes. A leaf is a pointer and a 32-bit integer,
 * and the trie asks the caller for the leaf's key through `makekey`. Each
 * leaf here is one allocation from the trie's memory context: the name in
 * wire form, its label offsets, and a six-byte header.
 */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <isc/mem.h>
#include <isc/result.h>
#include <isc/util.h>

#include <dns/name.h>
#include <dns/qp.h>

typedef struct exp_leaf {
	uint32_t index;
	uint8_t length; /* wire bytes */
	uint8_t labels; /* labels, the root included */
	uint8_t data[]; /* wire bytes, then one offset per label */
} exp_leaf_t;

/* The record is allocated to its last byte, not to the struct's padded size. */
#define EXP_LEAF_HEADER offsetof(exp_leaf_t, data)

typedef struct exp_bind {
	isc_mem_t *mctx;
	dns_qp_t *qp;
	exp_leaf_t **leaves; /* for the free; held outside the memory context */
	size_t count, cap;
} exp_bind_t;

/* Label offsets of an uncompressed absolute wire name; returns the count. */
static uint8_t
wire_offsets(const uint8_t *wire, size_t len, uint8_t *offsets) {
	size_t at = 0;
	uint8_t labels = 0;
	for (;;) {
		INSIST(at < len && labels < DNS_NAME_MAXLABELS);
		offsets[labels++] = (uint8_t)at;
		if (wire[at] == 0) {
			INSIST(at + 1 == len);
			return labels;
		}
		INSIST(wire[at] <= 63);
		at += 1 + (size_t)wire[at];
	}
}

static inline void
name_over(dns_name_t *name, uint8_t *wire, uint8_t length, uint8_t *offsets,
	  uint8_t labels) {
	*name = (dns_name_t)DNS_NAME_INITEMPTY;
	name->ndata = wire;
	name->length = length;
	name->labels = labels;
	name->offsets = offsets;
	name->attributes.readonly = true;
	name->attributes.absolute = true;
}

static void
leaf_attach(void *uctx, void *pval, uint32_t ival) {
	UNUSED(uctx);
	UNUSED(pval);
	UNUSED(ival);
}

static void
leaf_detach(void *uctx, void *pval, uint32_t ival) {
	UNUSED(uctx);
	UNUSED(pval);
	UNUSED(ival);
}

static size_t
leaf_makekey(dns_qpkey_t key, void *uctx, void *pval, uint32_t ival) {
	UNUSED(uctx);
	UNUSED(ival);
	exp_leaf_t *leaf = pval;
	dns_name_t name;
	name_over(&name, leaf->data, leaf->length, leaf->data + leaf->length,
		  leaf->labels);
	return dns_qpkey_fromname(key, &name);
}

static void
leaf_triename(void *uctx, char *buf, size_t size) {
	UNUSED(uctx);
	strlcpy(buf, "expanse-dns-bench", size);
}

static const dns_qpmethods_t methods = {
	leaf_attach,
	leaf_detach,
	leaf_makekey,
	leaf_triename,
};

exp_bind_t *
exp_bind_new(void) {
	exp_bind_t *t = calloc(1, sizeof(*t));
	INSIST(t != NULL);
	isc_mem_create(&t->mctx);
	dns_qp_create(t->mctx, &methods, NULL, &t->qp);
	return t;
}

/* 1 when the name was new, 0 when the trie already held it. */
int
exp_bind_insert(exp_bind_t *t, const uint8_t *wire, size_t len, uint32_t index) {
	uint8_t offsets[DNS_NAME_MAXLABELS];
	INSIST(len >= 1 && len <= DNS_NAME_MAXWIRE);
	uint8_t labels = wire_offsets(wire, len, offsets);
	size_t size = EXP_LEAF_HEADER + len + labels;
	exp_leaf_t *leaf = isc_mem_get(t->mctx, size);
	leaf->index = index;
	leaf->length = (uint8_t)len;
	leaf->labels = labels;
	memmove(leaf->data, wire, len);
	memmove(leaf->data + len, offsets, labels);
	isc_result_t result = dns_qp_insert(t->qp, leaf, index);
	if (result == ISC_R_EXISTS) {
		isc_mem_put(t->mctx, leaf, size);
		return 0;
	}
	INSIST(result == ISC_R_SUCCESS);
	if (t->count == t->cap) {
		t->cap = t->cap == 0 ? 1024 : t->cap * 2;
		t->leaves = realloc(t->leaves, t->cap * sizeof(*t->leaves));
		INSIST(t->leaves != NULL);
	}
	t->leaves[t->count++] = leaf;
	return 1;
}

/* What BIND's own lookup benchmark does after its load. */
void
exp_bind_compact(exp_bind_t *t) {
	dns_qp_compact(t->qp, DNS_QPGC_ALL);
}

size_t
exp_bind_len(exp_bind_t *t) {
	return dns_qp_memusage(t->qp).leaves;
}

/* Bytes the trie's memory context holds: chunks, metadata and the leaves. */
size_t
exp_bind_inuse(exp_bind_t *t) {
	return isc_mem_inuse(t->mctx);
}

/* The trie's own count of its chunks and metadata, the leaves excluded. */
size_t
exp_bind_trie_bytes(exp_bind_t *t) {
	return dns_qp_memusage(t->qp).bytes;
}

/* Bytes requested of the context for the name records alone. */
size_t
exp_bind_record_bytes(exp_bind_t *t) {
	size_t total = 0;
	for (size_t i = 0; i < t->count; i++) {
		total += EXP_LEAF_HEADER + t->leaves[i]->length +
			 t->leaves[i]->labels;
	}
	return total;
}

/* Chunks the trie has allocated. */
size_t
exp_bind_chunks(exp_bind_t *t) {
	return dns_qp_memusage(t->qp).chunk_count;
}

/* Frees everything; returns the bytes the context still held before its
 * destruction, which must be zero. */
size_t
exp_bind_free(exp_bind_t *t) {
	dns_qp_destroy(&t->qp);
	for (size_t i = 0; i < t->count; i++) {
		exp_leaf_t *leaf = t->leaves[i];
		isc_mem_put(t->mctx, leaf,
			    EXP_LEAF_HEADER + leaf->length + leaf->labels);
	}
	size_t left = isc_mem_inuse(t->mctx);
	isc_mem_destroy(&t->mctx);
	free(t->leaves);
	free(t);
	return left;
}

/*
 * Probe names, prepared outside every timed window: one `dns_name_t` per
 * probe over a shared block of wire bytes and offsets.
 */
typedef struct exp_names {
	dns_name_t *names;
	uint8_t *blob;
	size_t n, used, size;
} exp_names_t;

exp_names_t *
exp_names_new(size_t n, size_t wire_bytes) {
	exp_names_t *ns = calloc(1, sizeof(*ns));
	INSIST(ns != NULL);
	ns->n = n;
	/* A name of L wire bytes has at most (L + 1) / 2 labels. */
	ns->size = wire_bytes + (wire_bytes + n) / 2 + n + 1;
	ns->names = calloc(n == 0 ? 1 : n, sizeof(dns_name_t));
	ns->blob = malloc(ns->size);
	INSIST(ns->names != NULL && ns->blob != NULL);
	return ns;
}

const dns_name_t *
exp_names_set(exp_names_t *ns, size_t i, const uint8_t *wire, size_t len) {
	INSIST(i < ns->n && len >= 1 && len <= DNS_NAME_MAXWIRE);
	INSIST(ns->used + len + DNS_NAME_MAXLABELS <= ns->size + DNS_NAME_MAXLABELS);
	uint8_t offsets[DNS_NAME_MAXLABELS];
	uint8_t labels = wire_offsets(wire, len, offsets);
	INSIST(ns->used + len + labels <= ns->size);
	uint8_t *at = ns->blob + ns->used;
	memmove(at, wire, len);
	memmove(at + len, offsets, labels);
	ns->used += len + labels;
	name_over(&ns->names[i], at, (uint8_t)len, at + len, labels);
	return &ns->names[i];
}

void
exp_names_free(exp_names_t *ns) {
	free(ns->names);
	free(ns->blob);
	free(ns);
}

/* The trie key of a prepared name, for the pre-keyed arm; `out` holds
 * `sizeof(dns_qpkey_t)` bytes. */
size_t
exp_bind_key(const dns_name_t *name, uint8_t *out) {
	return dns_qpkey_fromname(out, name);
}

size_t
exp_bind_key_max(void) {
	return sizeof(dns_qpkey_t);
}

/* ---- timed entry points: 1 found (index in *out), 0 not found ---------- */

int
exp_bind_getname(exp_bind_t *t, const dns_name_t *name, uint32_t *out) {
	return dns_qp_getname(t->qp, name, NULL, out) == ISC_R_SUCCESS;
}

int
exp_bind_getkey(exp_bind_t *t, const uint8_t *key, size_t keylen, uint32_t *out) {
	return dns_qp_getkey(t->qp, key, keylen, NULL, out) == ISC_R_SUCCESS;
}

/* The name itself or its closest ancestor in the trie, in one call. */
int
exp_bind_ancestor(exp_bind_t *t, const dns_name_t *name, uint32_t *out) {
	isc_result_t result = dns_qp_lookup(t->qp, name, NULL, NULL, NULL, NULL, out);
	return result == ISC_R_SUCCESS || result == DNS_R_PARTIALMATCH;
}

/* The greatest name at or before `name` in the trie's order. */
int
exp_bind_predecessor(exp_bind_t *t, const dns_name_t *name, uint32_t *out) {
	dns_qpiter_t it;
	(void)dns_qp_lookup(t->qp, name, NULL, &it, NULL, NULL, NULL);
	return dns_qpiter_current(&it, NULL, NULL, out) == ISC_R_SUCCESS;
}
