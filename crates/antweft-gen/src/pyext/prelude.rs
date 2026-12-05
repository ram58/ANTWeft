//! The C the generated extensions start with: argument parsing, conversions shared by every
//! module, arenas, objects, callbacks' slots and the GIL helpers; and the Go library loader.

/// Helpers shared by every generated function.
pub(super) const PRELUDE: &str = r#"#define PY_SSIZE_T_CLEAN
#include <Python.h>
#include <limits.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stddef.h>
/* The stable ABI (`antweft package --abi3`): one module for every CPython from 3.11. The fast
   macros become the functions they stand for, and type names come through PyType_GetName. */
#ifdef Py_LIMITED_API
#undef PyTuple_GET_SIZE
#undef PyTuple_GET_ITEM
#undef PyTuple_SET_ITEM
#undef PyList_GET_SIZE
#undef PyList_GET_ITEM
#undef PyList_SET_ITEM
#define PyTuple_GET_SIZE(o) PyTuple_Size(o)
#define PyTuple_GET_ITEM(o, i) PyTuple_GetItem(o, i)
#define PyTuple_SET_ITEM(o, i, v) ((void)PyTuple_SetItem(o, i, v))
#define PyList_GET_SIZE(o) PyList_Size(o)
#define PyList_GET_ITEM(o, i) PyList_GetItem(o, i)
#define PyList_SET_ITEM(o, i, v) ((void)PyList_SetItem(o, i, v))
#define PyFloat_AS_DOUBLE(o) PyFloat_AsDouble(o)
#define PyDict_GET_SIZE(o) PyDict_Size(o)
#define PyUnicode_AsUTF8(o) PyUnicode_AsUTF8AndSize(o, NULL)
#define PyObject_CallOneArg(f, a) PyObject_CallFunctionObjArgs(f, a, NULL)
#if Py_LIMITED_API < 0x030D0000
#define PyMem_RawMalloc malloc
#define PyMem_RawCalloc calloc
#define PyMem_RawFree free
#endif
#ifndef Py_XSETREF
#define Py_XSETREF(dst, src) do { PyObject *aw_old_ = (PyObject *)(dst); (dst) = (src); Py_XDECREF(aw_old_); } while (0)
#endif
/* A type's name for messages: copied, as PyType_GetName may make a new string. Four rotate, so
   one message can name two types. */
static const char *aw_tname(PyTypeObject *t) {
    static char names[4][128];
    static int next;
    char *buf = names[next++ & 3];
    PyObject *n = PyType_GetName(t);
    const char *s = n ? PyUnicode_AsUTF8AndSize(n, NULL) : NULL;
    snprintf(buf, sizeof names[0], "%s", s ? s : "?");
    Py_XDECREF(n);
    if (!s) PyErr_Clear();
    return buf;
}
#define AW_TNAME(t) aw_tname((PyTypeObject *)(t))
#else
#define AW_TNAME(t) (((PyTypeObject *)(t))->tp_name)
#endif
/* `PyObject_Vectorcall` with positional arguments only (in the stable ABI from 3.12). */
#if !defined(Py_LIMITED_API) || Py_LIMITED_API >= 0x030C0000
#define aw_vectorcall(f, args, n) PyObject_Vectorcall(f, args, n, NULL)
#else
static PyObject *aw_vectorcall(PyObject *f, PyObject *const *args, size_t n) {
    PyObject *t = PyTuple_New((Py_ssize_t)n);
    if (!t) return NULL;
    for (size_t i = 0; i < n; i++) PyTuple_SET_ITEM(t, (Py_ssize_t)i, Py_NewRef(args[i]));
    PyObject *r = PyObject_Call(f, t, NULL);
    Py_DECREF(t);
    return r;
}
#endif
#ifndef Py_T_PYSSIZET /* before Python 3.12 */
#include <structmember.h>
#define Py_T_PYSSIZET T_PYSSIZET
#define Py_READONLY READONLY
#endif
/* Free-threaded Python: per-object critical sections. Before 3.13 there is always a
   GIL, and these are plain blocks. */
#ifndef Py_BEGIN_CRITICAL_SECTION
#define Py_BEGIN_CRITICAL_SECTION(op) {
#define Py_END_CRITICAL_SECTION() }
#endif
/* No GIL to hold: keeping it can't stop other threads writing a buffer during a call. */
#ifdef Py_GIL_DISABLED
#define AW_NO_GIL 1
#else
#define AW_NO_GIL 0
#endif

/* Match the call's arguments to the parameter names; used only when the call isn't plain
   positional with the right count. */
static int aw_parse(const char *fn, PyObject *const *args, Py_ssize_t nargs, PyObject *kwnames,
                    const char *const *names, Py_ssize_t n, PyObject **out) {
    if (nargs > n) {
        PyErr_Format(PyExc_TypeError, "%s() takes %zd argument%s but %zd %s given", fn, n,
                     n == 1 ? "" : "s", nargs, nargs == 1 ? "was" : "were");
        return -1;
    }
    for (Py_ssize_t i = 0; i < n; i++) out[i] = i < nargs ? args[i] : NULL;
    Py_ssize_t nk = kwnames ? PyTuple_GET_SIZE(kwnames) : 0;
    for (Py_ssize_t k = 0; k < nk; k++) {
        PyObject *key = PyTuple_GET_ITEM(kwnames, k);
        const char *ks = PyUnicode_AsUTF8(key);
        if (!ks) return -1;
        Py_ssize_t j = 0;
        while (j < n && strcmp(names[j], ks) != 0) j++;
        if (j == n) {
            PyErr_Format(PyExc_TypeError, "%s() got an unexpected keyword argument '%s'", fn, ks);
            return -1;
        }
        if (out[j]) {
            PyErr_Format(PyExc_TypeError, "%s() got multiple values for argument '%s'", fn, ks);
            return -1;
        }
        out[j] = args[nargs + k];
    }
    for (Py_ssize_t i = 0; i < n; i++) {
        if (!out[i]) {
            PyErr_Format(PyExc_TypeError, "%s() missing required argument '%s'", fn, names[i]);
            return -1;
        }
    }
    return 0;
}

static int aw_signed(PyObject *o, const char *fn, const char *arg, const char *ty, long long lo,
                     long long hi, long long *out) {
    if (!PyLong_Check(o) && !PyIndex_Check(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be int, not %.100s", fn, arg,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    int overflow = 0;
    long long v = PyLong_AsLongLongAndOverflow(o, &overflow);
    if (v == -1 && PyErr_Occurred()) return -1;
    if (overflow || v < lo || v > hi) {
        PyErr_Format(PyExc_OverflowError, "%s() argument '%s' must fit in %s (%lld to %lld)", fn,
                     arg, ty, lo, hi);
        return -1;
    }
    *out = v;
    return 0;
}

static int aw_unsigned(PyObject *o, const char *fn, const char *arg, const char *ty,
                       unsigned long long hi, unsigned long long *out) {
    if (!PyLong_Check(o) && !PyIndex_Check(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be int, not %.100s", fn, arg,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    PyObject *i = PyNumber_Index(o);
    if (!i) return -1;
    unsigned long long v = PyLong_AsUnsignedLongLong(i);
    Py_DECREF(i);
    int out_of_range = 0;
    if (v == (unsigned long long)-1 && PyErr_Occurred()) {
        if (!PyErr_ExceptionMatches(PyExc_OverflowError)) return -1;
        PyErr_Clear(); /* negative or too big: report the range below */
        out_of_range = 1;
    }
    if (out_of_range || v > hi) {
        PyErr_Format(PyExc_OverflowError, "%s() argument '%s' must fit in %s (0 to %llu)", fn,
                     arg, ty, hi);
        return -1;
    }
    *out = v;
    return 0;
}

static int aw_float(PyObject *o, const char *fn, const char *arg, double *out) {
    if (PyFloat_CheckExact(o)) {
        *out = PyFloat_AS_DOUBLE(o);
        return 0;
    }
    double v = PyFloat_AsDouble(o);
    if (v == -1.0 && PyErr_Occurred()) {
        if (!PyErr_ExceptionMatches(PyExc_TypeError)) return -1;
        PyErr_Clear();
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be float, not %.100s", fn, arg,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    *out = v;
    return 0;
}

static int aw_bool(PyObject *o, const char *fn, const char *arg, bool *out) {
    if (!PyBool_Check(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be bool, not %.100s", fn, arg,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    *out = o == Py_True;
    return 0;
}

static int aw_str(PyObject *o, const char *fn, const char *arg, const char **p, Py_ssize_t *n) {
    if (!PyUnicode_Check(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be str, not %.100s", fn, arg,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    /* Cached on the str object and always valid UTF-8; raises on lone surrogates. The caller's
       reference keeps it alive for the whole call. */
    *p = PyUnicode_AsUTF8AndSize(o, n);
    return *p ? 0 : -1;
}

static int aw_bytes(PyObject *o, const char *fn, const char *arg, Py_buffer *view) {
    if (PyUnicode_Check(o) || !PyObject_CheckBuffer(o)) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' must be bytes-like (bytes, bytearray, memoryview), not %.100s",
                     fn, arg, AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    return PyObject_GetBuffer(o, view, PyBUF_SIMPLE);
}

/* A writable bytes argument the GIL can't protect during the call (a callback releases it, or
   there is no GIL): the call reads a private copy. `*orig` keeps the buffer's own pointer, put
   back before the buffer is released. Bytes parameters are read-only (`&[u8]`, `const uint8_t *`),
   so nothing is lost. */
static int aw_private_bytes(Py_buffer *v, void **orig) {
    void *c = PyMem_Malloc(v->len ? (size_t)v->len : 1);
    if (!c) {
        PyErr_NoMemory();
        return -1;
    }
    memcpy(c, v->buf, (size_t)v->len);
    *orig = v->buf;
    v->buf = c;
    v->readonly = 1;
    return 0;
}

/* A list crossing the boundary: `len` items in their boundary form (numbers as themselves,
   str/bytes as aw_buf, nested lists as aw_list). */
typedef struct {
    void *ptr;
    size_t len;
} aw_list;

/* A map: its keys and values as two parallel lists. */
typedef struct {
    aw_list keys;
    aw_list values;
} aw_map;

/* Everything one call allocates or borrows while converting its list arguments, released when
   the call ends (on error paths too). */
typedef struct {
    int kind; /* 0 memory, 1 a sequence object, 2 a pinned buffer, 3 an inline one, 4 a pooled block */
    void *p;
} aw_held;
typedef struct {
    aw_held *items; /* `small` until more than 8 are held */
    aw_held small[8];
    Py_buffer views[2]; /* the first buffers pinned, without a heap allocation */
    int nviews;
    size_t n, cap;
    size_t bytes; /* list data copied or pinned for the call, for the GIL policy */
    int writable; /* a writable bytes-like item was pinned: keep the GIL (the GIL policy) */
    /* The GIL can't protect writable items during this call (a callback releases it, or there
       is none): each one gets a private copy instead. */
    int copy_writable;
    /* Writable numeric buffers passed zero-copy: copied before a call releases the GIL. */
    struct aw_shared { aw_list *slot; size_t size; } *shared;
    size_t nshared, shared_cap;
} aw_arena;

static int aw_hold(aw_arena *a, int kind, void *p) {
    if (!a->items) {
        a->items = a->small;
        a->cap = sizeof a->small / sizeof a->small[0];
    }
    if (a->n == a->cap) {
        size_t cap = a->cap * 2;
        aw_held *items = a->items == a->small ? PyMem_Malloc(cap * sizeof *items)
                                              : PyMem_Realloc(a->items, cap * sizeof *items);
        if (!items) {
            PyErr_NoMemory();
            return -1;
        }
        if (a->items == a->small) memcpy(items, a->small, sizeof a->small);
        a->items = items;
        a->cap = cap;
    }
    a->items[a->n].kind = kind;
    a->items[a->n].p = p;
    a->n++;
    return 0;
}

static void *aw_alloc(aw_arena *a, size_t size);

/* `n` items of `size` bytes, refusing a count whose size overflows. */
static void *aw_alloc_n(aw_arena *a, size_t n, size_t size) {
    if (size && n > SIZE_MAX / size) {
        PyErr_NoMemory();
        return NULL;
    }
    return aw_alloc(a, n * size);
}

static void *aw_alloc(aw_arena *a, size_t size) {
    void *p = PyMem_Malloc(size ? size : 1);
    if (!p) {
        PyErr_NoMemory();
        return NULL;
    }
    if (aw_hold(a, 0, p) < 0) {
        PyMem_Free(p);
        return NULL;
    }
    return p;
}

/* Copies of big writable buffers (copy-then-release) reuse a few blocks: allocating megabytes
   per call is slow where the allocator returns big blocks to the OS each time (Windows: 2.7x of
   PyO3 for 8 MB, first CI run of M2). Taken and returned with the GIL held; free-threaded Python
   has no GIL, so there a lock guards the slots. */
#define AW_POOL_SLOTS 4
#define AW_POOL_MAX ((size_t)64 << 20)
typedef union {
    long double ld;
    double d;
    long long ll;
    void *p;
} aw_align; /* max_align_t without needing C11's stddef.h, which MSVC's C mode may lack */
typedef struct {
    size_t cap;
    aw_align align;
} aw_block; /* header in front of each block's data */
static aw_block *aw_pool[AW_POOL_SLOTS];
#ifdef Py_GIL_DISABLED
static PyMutex aw_pool_lock;
#define AW_POOL_LOCK() PyMutex_Lock(&aw_pool_lock)
#define AW_POOL_UNLOCK() PyMutex_Unlock(&aw_pool_lock)
#else
#define AW_POOL_LOCK() ((void)0)
#define AW_POOL_UNLOCK() ((void)0)
#endif

static void aw_pool_put(void *data) {
    aw_block *b = (aw_block *)((char *)data - offsetof(aw_block, align));
    if (b->cap <= AW_POOL_MAX) {
        AW_POOL_LOCK();
        for (int i = 0; i < AW_POOL_SLOTS; i++) {
            if (!aw_pool[i]) {
                aw_pool[i] = b;
                AW_POOL_UNLOCK();
                return;
            }
        }
        AW_POOL_UNLOCK();
    }
    PyMem_RawFree(b);
}

/* `n` bytes for the call, from the pool when a block is big enough (smallest that fits). */
static void *aw_big(aw_arena *a, size_t n) {
    int best = -1;
    aw_block *b = NULL;
    AW_POOL_LOCK();
    for (int i = 0; i < AW_POOL_SLOTS; i++) {
        if (aw_pool[i] && aw_pool[i]->cap >= n && (best < 0 || aw_pool[i]->cap < aw_pool[best]->cap)) best = i;
    }
    if (best >= 0) {
        b = aw_pool[best];
        aw_pool[best] = NULL;
    }
    AW_POOL_UNLOCK();
    if (!b) {
        b = PyMem_RawMalloc(offsetof(aw_block, align) + (n ? n : 1));
        if (!b) {
            PyErr_NoMemory();
            return NULL;
        }
        b->cap = n;
    }
    void *data = (char *)b + offsetof(aw_block, align);
    if (aw_hold(a, 4, data) < 0) {
        aw_pool_put(data);
        return NULL;
    }
    return data;
}

/* A native object held by a Python object. Every class shares this layout. */
typedef struct {
    PyObject_HEAD
    void *h;              /* the native object; NULL once closed */
    void *pending;        /* closed while calls were using it: the last of them frees it */
    void (*drop)(void *); /* the class's drop function */
    Py_ssize_t busy;      /* calls using it right now */
    PyObject *weak;
} aw_object;

/* A call is done with an object: the last call after a close() frees it. The fields change
   inside the object's critical section (free-threaded Python); the drop runs outside it. */
static void aw_obj_done(aw_object *o) {
    void *h = NULL;
    Py_BEGIN_CRITICAL_SECTION(o);
    if (--o->busy == 0 && o->pending) {
        h = o->pending;
        o->pending = NULL;
    }
    Py_END_CRITICAL_SECTION();
    if (h) o->drop(h);
}

static void aw_release(aw_arena *a) {
    for (size_t i = a->n; i-- > 0;) {
        void *p = a->items[i].p;
        switch (a->items[i].kind) {
        case 0: PyMem_Free(p); break;
        case 1: Py_DECREF((PyObject *)p); break;
        case 2: PyBuffer_Release((Py_buffer *)p); PyMem_Free(p); break;
        case 4: aw_pool_put(p); break;
        case 5: aw_obj_done((aw_object *)p); Py_DECREF((PyObject *)p); break;
        default: PyBuffer_Release((Py_buffer *)p); break; /* 3: one of a->views */
        }
    }
    if (a->items != a->small) PyMem_Free(a->items);
    PyMem_Free(a->shared);
}

/* Pins `o`'s buffer for the call: the Py_buffer lives in the arena (inline for the first two),
   and is released when the call ends. NULL with an exception set on failure. */
static Py_buffer *aw_pin(aw_arena *a, PyObject *o, int flags) {
    int inline_ = a->nviews < (int)(sizeof a->views / sizeof a->views[0]);
    Py_buffer *v = inline_ ? &a->views[a->nviews] : PyMem_Malloc(sizeof *v);
    if (!v) {
        PyErr_NoMemory();
        return NULL;
    }
    if (PyObject_GetBuffer(o, v, flags) < 0) {
        if (!inline_) PyMem_Free(v);
        return NULL;
    }
    if (aw_hold(a, inline_ ? 3 : 2, v) < 0) {
        PyBuffer_Release(v);
        if (!inline_) PyMem_Free(v);
        return NULL;
    }
    if (inline_) a->nviews++;
    return v;
}

/* An object argument (or a method's `self`): an instance of `cls` that isn't closed. It's counted
   as busy for the call, so a close() from another thread waits for the call to finish. */
static int aw_obj_in(PyObject *o, PyObject *cls, const char *fn, const char *path, aw_arena *a, void **out) {
    const char *cname = AW_TNAME(cls);
    const char *dot = strrchr(cname, '.');
    cname = dot ? dot + 1 : cname;
    if (!PyObject_TypeCheck(o, (PyTypeObject *)cls)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be %s, not %.100s", fn, path, cname,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    aw_object *ob = (aw_object *)o;
    /* Check and count in one step, so a close() on another thread lands before or after. */
    void *h;
    Py_BEGIN_CRITICAL_SECTION(o);
    h = ob->h;
    if (h) ob->busy++;
    Py_END_CRITICAL_SECTION();
    if (!h) {
        if (strcmp(path, "self") == 0)
            PyErr_Format(PyExc_ValueError, "this %s is closed", cname);
        else
            PyErr_Format(PyExc_ValueError, "%s() argument '%s' is a closed %s", fn, path, cname);
        return -1;
    }
    if (aw_hold(a, 5, Py_NewRef(o)) < 0) {
        Py_DECREF(o);
        aw_obj_done(ob);
        return -1;
    }
    *out = h;
    return 0;
}

/* A returned object: a new Python object owning the handle. */
static PyObject *aw_obj_out(void *h, PyObject *cls, void (*drop)(void *)) {
    PyTypeObject *t = (PyTypeObject *)cls;
    aw_object *o = (aw_object *)((allocfunc)PyType_GetSlot(t, Py_tp_alloc))(t, 0);
    if (!o) {
        drop(h);
        return NULL;
    }
    o->h = h;
    o->drop = drop;
    return (PyObject *)o;
}

static void aw_obj_dealloc(PyObject *self) {
    aw_object *o = (aw_object *)self;
    PyTypeObject *tp = Py_TYPE(self);
    if (o->weak) PyObject_ClearWeakRefs(self);
    if (o->h) o->drop(o->h);
    if (o->pending) o->drop(o->pending); /* can't happen: calls hold a reference */
    ((freefunc)PyType_GetSlot(tp, Py_tp_free))(self);
    Py_DECREF(tp);
}

/* close(): frees the native object now, or, if calls are using it, when the last one ends. */
static PyObject *aw_obj_close(PyObject *self, PyObject *unused) {
    (void)unused;
    aw_object *o = (aw_object *)self;
    void *h = NULL;
    Py_BEGIN_CRITICAL_SECTION(self);
    if (o->h) {
        h = o->h;
        o->h = NULL;
        if (o->busy) {
            o->pending = h;
            h = NULL;
        }
    }
    Py_END_CRITICAL_SECTION();
    if (h) o->drop(h);
    Py_RETURN_NONE;
}

static PyObject *aw_obj_enter(PyObject *self, PyObject *unused) {
    (void)unused;
    if (!((aw_object *)self)->h) {
        PyErr_Format(PyExc_ValueError, "this %s is closed", AW_TNAME(Py_TYPE(self)));
        return NULL;
    }
    return Py_NewRef(self);
}

static PyObject *aw_obj_exit(PyObject *self, PyObject *const *args, Py_ssize_t nargs) {
    (void)args;
    (void)nargs;
    return aw_obj_close(self, NULL);
}

/* A Python callable passed to native code for one call: a trampoline and its context. */
typedef struct {
    int32_t (*call)(void *ctx, const void *args, void *out);
    void *ctx;
} aw_callback;

/* One callback's state for the call: the callable, the first exception it raised (re-raised when
   the native function returns), and the memory its results live in until then. */
typedef struct {
    PyObject *fn;
    PyObject *type, *value, *tb;
    aw_arena ar;
} aw_cb_ctx;

/* The callback raised (or its result didn't convert): keep the first exception, unchanged. */
static void aw_cb_fail(aw_cb_ctx *c) {
    if (c->type) {
        PyErr_Clear();
        return;
    }
    PyErr_Fetch(&c->type, &c->value, &c->tb);
    PyErr_NormalizeException(&c->type, &c->value, &c->tb);
    if (c->tb && c->value) PyException_SetTraceback(c->value, c->tb);
}

/* A callback's result didn't convert: say so as a result, not an argument, keeping the type
   ("f() argument 'cb()' must be int" -> "f() callback result 'cb()' must be int"). */
static void aw_cb_bad_result(const char *from, const char *to) {
    PyObject *t, *v, *tb;
    PyErr_Fetch(&t, &v, &tb);
    PyErr_NormalizeException(&t, &v, &tb);
    PyObject *msg = v ? PyObject_Str(v) : NULL;
    PyObject *a = PyUnicode_FromString(from), *b = PyUnicode_FromString(to);
    PyObject *fixed = msg && a && b ? PyUnicode_Replace(msg, a, b, 1) : NULL;
    PyObject *nv = fixed ? PyObject_CallOneArg(t, fixed) : NULL;
    if (nv) {
        Py_DECREF(v);
        v = nv;
    }
    Py_XDECREF(fixed);
    Py_XDECREF(a);
    Py_XDECREF(b);
    Py_XDECREF(msg);
    PyErr_Clear();
    PyErr_Restore(t, v, tb);
}

static void aw_cb_done(aw_cb_ctx *c) {
    aw_release(&c->ar);
    Py_XDECREF(c->type);
    Py_XDECREF(c->value);
    Py_XDECREF(c->tb);
}

/* A plain C function pointer can't carry a context: each such parameter has
   AW_SLOTS generated trampolines, each its own function, reading its own slot. A slot holds a
   reference-counted callback context, so one cleared on another thread is never freed while a
   trampoline is using it. Slots change with the GIL held (or this lock, without a GIL). */
#define AW_SLOTS 64
typedef struct {
    aw_cb_ctx c;
    Py_ssize_t refs;
} aw_slotted;
#ifdef Py_GIL_DISABLED
static PyMutex aw_slot_lock;
#define AW_SLOT_LOCK() PyMutex_Lock(&aw_slot_lock)
#define AW_SLOT_UNLOCK() PyMutex_Unlock(&aw_slot_lock)
#else
#define AW_SLOT_LOCK() ((void)0)
#define AW_SLOT_UNLOCK() ((void)0)
#endif

static aw_slotted *aw_slotted_new(PyObject *fn) {
    aw_slotted *s = PyMem_RawCalloc(1, sizeof *s);
    if (!s) {
        PyErr_NoMemory();
        return NULL;
    }
    s->c.fn = Py_NewRef(fn);
    s->refs = 1;
    return s;
}

/* Drop one reference (the GIL held); the last frees the context. */
static void aw_slotted_unref(aw_slotted *s) {
    AW_SLOT_LOCK();
    int last = --s->refs == 0;
    AW_SLOT_UNLOCK();
    if (last) {
        aw_cb_done(&s->c);
        Py_DECREF(s->c.fn);
        PyMem_RawFree(s);
    }
}

/* A free slot for `s` (which the slot then also holds), or -1 with RuntimeError. */
static int aw_slot_take(aw_slotted **slots, aw_slotted *s, const char *fn, const char *arg) {
    AW_SLOT_LOCK();
    for (int k = 0; k < AW_SLOTS; k++) {
        if (!slots[k]) {
            slots[k] = s;
            s->refs++;
            AW_SLOT_UNLOCK();
            return k;
        }
    }
    AW_SLOT_UNLOCK();
    PyErr_Format(PyExc_RuntimeError,
                 "%s() argument '%s': %d calls are already using a callback here at once; wait for one to finish",
                 fn, arg, AW_SLOTS);
    return -1;
}

/* Empty slot k; a trampoline reading it afterwards calls nothing. */
static void aw_slot_release(aw_slotted **slots, int k) {
    AW_SLOT_LOCK();
    aw_slotted *s = slots[k];
    slots[k] = NULL;
    AW_SLOT_UNLOCK();
    if (s) aw_slotted_unref(s);
}

/* The context in slot k with a reference for the caller, or NULL (the GIL held). */
static aw_slotted *aw_slot_get(aw_slotted **slots, int k) {
    AW_SLOT_LOCK();
    aw_slotted *s = slots[k];
    if (s) s->refs++;
    AW_SLOT_UNLOCK();
    return s;
}

typedef PyObject *(*aw_fastcall)(PyObject *, PyObject *const *, Py_ssize_t, PyObject *);

/* A class's constructor from tp_new's tuple and dict, through its fast-call wrapper. */
static PyObject *aw_call_kw(aw_fastcall w, PyObject *args, PyObject *kw) {
    Py_ssize_t n = PyTuple_GET_SIZE(args);
#ifdef Py_LIMITED_API
    /* No direct access to a tuple's items: borrowed references, copied out. */
    PyObject *pos_[16];
    PyObject **pos = n <= 16 ? pos_ : PyMem_Malloc((size_t)n * sizeof *pos);
    if (!pos) return PyErr_NoMemory();
    for (Py_ssize_t q = 0; q < n; q++) pos[q] = PyTuple_GetItem(args, q);
#define AW_POS_FREE() do { if (pos != pos_) PyMem_Free(pos); } while (0)
#else
    PyObject **pos = ((PyTupleObject *)args)->ob_item;
#define AW_POS_FREE() ((void)0)
#endif
    if (!kw || PyDict_GET_SIZE(kw) == 0) {
        PyObject *r0 = w(NULL, pos, n, NULL);
        AW_POS_FREE();
        return r0;
    }
    Py_ssize_t k = PyDict_GET_SIZE(kw), i = 0, j = 0;
    PyObject **argv = PyMem_Malloc((size_t)(n + k) * sizeof *argv);
    PyObject *names = PyTuple_New(k);
    if (!argv || !names) {
        PyMem_Free(argv);
        Py_XDECREF(names);
        AW_POS_FREE();
        return PyErr_NoMemory();
    }
    for (; i < n; i++) argv[i] = pos[i];
    AW_POS_FREE();
#undef AW_POS_FREE
    PyObject *key, *value;
    Py_ssize_t at = 0;
    while (PyDict_Next(kw, &at, &key, &value)) {
        argv[n + j] = value;
        PyTuple_SET_ITEM(names, j, Py_NewRef(key));
        j++;
    }
    PyObject *r = w(NULL, argv, n, names);
    PyMem_Free(argv);
    Py_DECREF(names);
    return r;
}

/* A sequence's items from aw_seq, borrowed while it's held. */
#ifdef Py_LIMITED_API
#define AW_SEQ_SIZE(s) PyTuple_Size(s)
static PyObject **aw_seq_items(PyObject *s, aw_arena *a) {
    Py_ssize_t n = PyTuple_Size(s);
    PyObject **v = aw_alloc(a, (size_t)(n > 0 ? n : 1) * sizeof *v);
    if (!v) return NULL;
    for (Py_ssize_t i = 0; i < n; i++) v[i] = PyTuple_GetItem(s, i);
    return v;
}
#else
#define AW_SEQ_SIZE(s) PySequence_Fast_GET_SIZE(s)
#define aw_seq_items(s, a) PySequence_Fast_ITEMS(s)
#endif

/* A list argument as a sequence whose items stay alive for the call. A str or bytes is refused:
   it is a sequence, but never what a list parameter means. */
static PyObject *aw_seq(PyObject *o, const char *fn, const char *path, const char *what, aw_arena *a) {
    if (PyUnicode_Check(o) || PyBytes_Check(o) || PyByteArray_Check(o) || !PySequence_Check(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be %s, not %.100s", fn, path, what,
                     AW_TNAME(Py_TYPE(o)));
        return NULL;
    }
#if defined(Py_LIMITED_API)
    /* The stable ABI has no direct access to a list's items: a tuple, read through aw_seq_items. */
    PyObject *s = PySequence_Tuple(o);
#elif defined(Py_GIL_DISABLED)
    /* No GIL: another thread may change a list while it's read, so read a snapshot of it. */
    PyObject *s = PyList_Check(o) ? PySequence_Tuple(o) : PySequence_Fast(o, "");
#else
    PyObject *s = PySequence_Fast(o, "");
#endif
    if (!s) return NULL;
    if (aw_hold(a, 1, s) < 0) {
        Py_DECREF(s);
        return NULL;
    }
    return s;
}

/* A dict's keys and values, taken together so they pair up even if another thread changes the
   dict (free-threaded Python); both are held for the call. */
static int aw_dict_split(PyObject *o, aw_arena *a, PyObject **k, PyObject **v) {
    Py_BEGIN_CRITICAL_SECTION(o);
    *k = PyDict_Keys(o);
    *v = *k ? PyDict_Values(o) : NULL;
    Py_END_CRITICAL_SECTION();
    if (!*k || !*v || aw_hold(a, 1, *k) < 0) {
        Py_XDECREF(*k);
        Py_XDECREF(*v);
        return -1;
    }
    if (aw_hold(a, 1, *v) < 0) {
        Py_DECREF(*v);
        return -1;
    }
    return 0;
}

/* A numeric item's name, e.g. "float64", for messages. */
static const char *aw_num_name(char kind, size_t size) {
    static const char *const names[3][4] = {{"int8", "int16", "int32", "int64"},
                                            {"uint8", "uint16", "uint32", "uint64"},
                                            {"?", "float16", "float32", "float64"}};
    int k = kind == 'i' ? 0 : kind == 'u' ? 1 : 2;
    int s = size == 1 ? 0 : size == 2 ? 1 : size == 4 ? 2 : size == 8 ? 3 : -1;
    return s < 0 ? "?" : names[k][s];
}

/* The format letter a parameter needs, e.g. 'd' for float64. */
static char aw_num_letter(char kind, size_t size) {
    if (kind == 'f') return size == 4 ? 'f' : 'd';
    char c = size == 1 ? 'b' : size == 2 ? 'h' : size == 4 ? 'i' : 'q';
    return kind == 'u' ? (char)(c - 'a' + 'A') : c;
}

/* What a buffer format holds: kind 'i', 'u' or 'f' (0 if it isn't one plain number), and
   whether its byte order is the machine's. Sizes come from the buffer's itemsize. */
static char aw_format_kind(const char *f, int *native) {
    *native = 1;
    if (!f) return 'u'; /* no format means unsigned bytes */
    if (*f == '@' || *f == '=') f++;
    else if (*f == '<' || *f == '>' || *f == '!') {
        *native = (*f == '<') == (PY_LITTLE_ENDIAN != 0);
        f++;
    }
    if (!f[0] || f[1]) return 0;
    if (strchr("bhilqn", *f)) return 'i';
    if (strchr("BHILQN", *f)) return 'u';
    if (strchr("efd", *f)) return 'f';
    return 0;
}

/* A buffer (array.array, memoryview, NumPy array) passed for a list of numbers.
   Returns 0 if `o` isn't a buffer (the caller copies it as a sequence), 1 if `out` now points at
   the buffer's own memory, -1 with TypeError if the buffer doesn't hold exactly this item type in
   one contiguous dimension: it is never reinterpreted. bytes and bytearray stay refused. */
static int aw_numbuf(PyObject *o, const char *fn, const char *path, char kind, size_t size, aw_arena *a,
                     aw_list *out) {
    if (PyUnicode_Check(o) || PyBytes_Check(o) || PyByteArray_Check(o) || !PyObject_CheckBuffer(o)) return 0;
    Py_buffer *v = aw_pin(a, o, PyBUF_RECORDS_RO);
    if (!v) return -1;
    const char *need = aw_num_name(kind, size);
    char letter = aw_num_letter(kind, size);
    const char *fmt = v->format ? v->format : "B";
    int native;
    char got = aw_format_kind(v->format, &native);
    if (v->ndim != 1) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' is a %d-dimensional buffer; it needs one dimension of %s ('%c')", fn,
                     path, v->ndim, need, letter);
        return -1;
    }
    if (got != kind || (size_t)v->itemsize != size) {
        if (got)
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' is a buffer of %s ('%s'); it needs %s ('%c')", fn,
                         path, aw_num_name(got, (size_t)v->itemsize), fmt, need, letter);
        else
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' is a buffer of format '%.50s'; it needs %s ('%c')",
                         fn, path, fmt, need, letter);
        return -1;
    }
    if (!native) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' is a buffer of %s in the other byte order ('%s'); it needs the "
                     "machine's ('%c')",
                     fn, path, need, fmt, letter);
        return -1;
    }
    if (!PyBuffer_IsContiguous(v, 'C')) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' is a buffer that isn't contiguous; it needs contiguous %s "
                     "(e.g. numpy.ascontiguousarray)",
                     fn, path, need);
        return -1;
    }
    out->len = (size_t)v->len / size;
    a->bytes += (size_t)v->len;
    if ((uintptr_t)v->buf % size) {
        /* Misaligned (a sliced or cast view): native code needs aligned items, so copy. */
        void *p = aw_alloc(a, (size_t)v->len);
        if (!p) return -1;
        memcpy(p, v->buf, (size_t)v->len);
        out->ptr = p;
        return 1;
    }
    out->ptr = v->buf;
    if (!v->readonly) {
        if (a->nshared == a->shared_cap) {
            size_t cap = a->shared_cap ? a->shared_cap * 2 : 4;
            struct aw_shared *sh = PyMem_Realloc(a->shared, cap * sizeof *sh);
            if (!sh) {
                PyErr_NoMemory();
                return -1;
            }
            a->shared = sh;
            a->shared_cap = cap;
        }
        a->shared[a->nshared].slot = out;
        a->shared[a->nshared].size = size;
        a->nshared++;
    }
    return 1;
}

/* Rule 7 with decision 1 (copy-then-release): before a call releases the GIL, writable numeric
   buffers are copied into the call's own memory, so no other thread can change them under native
   code. Below the threshold they stay zero-copy and the GIL is kept. */
static int aw_unshare(aw_arena *a) {
    for (size_t i = 0; i < a->nshared; i++) {
        aw_list *l = a->shared[i].slot;
        size_t n = l->len * a->shared[i].size;
        void *p = aw_big(a, n);
        if (!p) return -1;
        memcpy(p, l->ptr, n);
        l->ptr = p;
    }
    a->nshared = 0;
    return 0;
}

/* The path to item i, e.g. "rows[2]", for error messages; built only when an item is wrong. */
#define AW_ITEM_PATH(buf, path, i) snprintf((buf), sizeof (buf), "%s[%zd]", (path), (Py_ssize_t)(i))

/* The thread state a call saved when it released the GIL. A callback arriving on
   that same thread during the call restores it directly; PyGILState_Ensure would look it up and
   keep counts. Callbacks from other threads (Go, native threads) take the general path. */
#if defined(_MSC_VER) && !defined(__clang__)
#define AW_THREAD_LOCAL __declspec(thread) /* MSVC's C mode before C11 */
#else
#define AW_THREAD_LOCAL _Thread_local
#endif
static AW_THREAD_LOCAL PyThreadState *aw_saved_ts;
typedef struct {
    PyThreadState *ts;
    PyGILState_STATE g;
} aw_gil;
static inline aw_gil aw_gil_take(void) {
    aw_gil s = {aw_saved_ts, PyGILState_UNLOCKED};
    if (s.ts) {
        aw_saved_ts = NULL; /* a nested call saves its own */
        PyEval_RestoreThread(s.ts);
    } else {
        s.g = PyGILState_Ensure();
    }
    return s;
}
static inline void aw_gil_give(aw_gil s) {
    if (s.ts) {
        (void)PyEval_SaveThread();
        aw_saved_ts = s.ts;
    } else {
        PyGILState_Release(s.g);
    }
}

/* Run `stmt` with the GIL released when `release` is true, otherwise holding it (the GIL policy). */
#define AW_CALL(release, stmt)                                  \
    do {                                                        \
        if (release) {                                          \
            PyThreadState *aw_prev_ts = aw_saved_ts;            \
            PyThreadState *aw_ts = PyEval_SaveThread();         \
            aw_saved_ts = aw_ts;                                \
            stmt;                                               \
            aw_saved_ts = aw_prev_ts;                           \
            PyEval_RestoreThread(aw_ts);                        \
        } else {                                                \
            stmt;                                               \
        }                                                       \
    } while (0)

/* A string or bytes value from Rust (`AwBuf` in the shim crate). */
typedef struct {
    uint8_t *ptr;
    size_t len;
    bool owned;
} aw_buf;

/* A bytes-like value inside a list or option, pinned for the call. */
static int aw_buf_in(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_buf *out) {
    if (PyUnicode_Check(o) || !PyObject_CheckBuffer(o)) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' must be bytes-like (bytes, bytearray, memoryview), not %.100s", fn, path,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    Py_buffer *v = aw_pin(a, o, PyBUF_SIMPLE);
    if (!v) return -1;
    if (!v->readonly && a->copy_writable) {
        void *p = aw_alloc(a, (size_t)v->len);
        if (!p) return -1;
        memcpy(p, v->buf, (size_t)v->len);
        out->ptr = (uint8_t *)p;
        out->len = (size_t)v->len;
        out->owned = false;
        a->bytes += (size_t)v->len;
        return 0;
    }
    if (!v->readonly) a->writable = 1;
    out->ptr = (uint8_t *)v->buf;
    out->len = (size_t)v->len;
    out->owned = false;
    a->bytes += (size_t)v->len;
    return 0;
}

/* One enum: its IntEnum class, plain int value -> member, and, when the values span at
   most 256, a table of members by value - lo, so crossing costs no dict lookup (first CI run of
   M2: 2.1x of a plain call through the dict alone). */
typedef struct {
    const char *name;
    PyObject *cls;
    PyObject *vals;
    PyObject **table; /* NULL when the values are spread out */
    long long lo;
    size_t span;
} aw_enum;

/* Builds the enum as an enum.IntEnum in module `mod`, with its value dict and table. */
static int aw_make_enum(PyObject *mod, const char *modname, aw_enum *e, const char *const *names,
                        const long long *values, Py_ssize_t n) {
    int rc = -1;
    PyObject *em = NULL, *ie = NULL, *members = NULL, *args = NULL, *kw = NULL, *c = NULL, *d = NULL, *it = NULL;
    PyObject *x;
    if (!(em = PyImport_ImportModule("enum"))) goto out;
    if (!(ie = PyObject_GetAttrString(em, "IntEnum"))) goto out;
    if (!(members = PyList_New(n))) goto out;
    for (Py_ssize_t i = 0; i < n; i++) {
        PyObject *t = Py_BuildValue("(sL)", names[i], values[i]);
        if (!t) goto out;
        PyList_SET_ITEM(members, i, t);
    }
    if (!(args = Py_BuildValue("(sO)", e->name, members))) goto out;
    if (!(kw = Py_BuildValue("{s:s,s:s}", "module", modname, "qualname", e->name))) goto out;
    if (!(c = PyObject_Call(ie, args, kw))) goto out;
    if (!(d = PyDict_New())) goto out;
    if (!(it = PyObject_GetIter(c))) goto out;
    while ((x = PyIter_Next(it))) {
        /* Plain int keys: an int argument then compares as int to int, the fast path. */
        long long v = PyLong_AsLongLong(x);
        PyObject *k = (v == -1 && PyErr_Occurred()) ? NULL : PyLong_FromLongLong(v);
        int bad = !k || PyDict_SetItem(d, k, x) < 0;
        Py_XDECREF(k);
        if (!bad && e->table) e->table[v - e->lo] = x; /* borrowed: the dict keeps it for good */
        Py_DECREF(x);
        if (bad) goto out;
    }
    if (PyErr_Occurred()) goto out;
    if (PyModule_AddObjectRef(mod, e->name, c) < 0) goto out;
    e->cls = c;
    e->vals = d;
    c = d = NULL;
    rc = 0;
out:
    Py_XDECREF(em);
    Py_XDECREF(ie);
    Py_XDECREF(members);
    Py_XDECREF(args);
    Py_XDECREF(kw);
    Py_XDECREF(c);
    Py_XDECREF(d);
    Py_XDECREF(it);
    return rc;
}

/* The member for value v, borrowed; NULL (no exception) if v isn't one of the enum's values. */
static PyObject *aw_enum_member(aw_enum *e, long long v, int *err) {
    *err = 0;
    if (e->table) {
        unsigned long long i = (unsigned long long)v - (unsigned long long)e->lo;
        return i < e->span ? e->table[i] : NULL;
    }
    PyObject *k = PyLong_FromLongLong(v);
    if (!k) {
        *err = 1;
        return NULL;
    }
    PyObject *m = PyDict_GetItemWithError(e->vals, k);
    Py_DECREF(k);
    if (!m && PyErr_Occurred()) *err = 1;
    return m;
}

/* An enum argument: a member of the class (always valid), or a plain int equal to one of its values. */
static int aw_enum_in(PyObject *o, aw_enum *e, const char *fn, const char *path, long long *out) {
    if (PyObject_TypeCheck(o, (PyTypeObject *)e->cls)) {
        *out = PyLong_AsLongLong(o);
        return *out == -1 && PyErr_Occurred() ? -1 : 0;
    }
    if (!PyLong_CheckExact(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be %s, not %.100s", fn, path, e->name,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    int overflow = 0, err;
    long long v = PyLong_AsLongLongAndOverflow(o, &overflow);
    if (v == -1 && PyErr_Occurred()) return -1;
    if (!overflow && aw_enum_member(e, v, &err)) {
        *out = v;
        return 0;
    }
    if (!overflow && err) return -1;
    PyErr_Format(PyExc_ValueError, "%s() argument '%s': %R is not a valid %s", fn, path, o, e->name);
    return -1;
}

/* Text inside a list, option or record: CPython's UTF-8, with a reference held for the call. With
   the GIL released another thread could otherwise free it, e.g. by replacing a list item. */
static int aw_str_held(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_buf *out) {
    const char *t;
    Py_ssize_t tn;
    if (aw_str(o, fn, path, &t, &tn) < 0) return -1;
    if (aw_hold(a, 1, Py_NewRef(o)) < 0) {
        Py_DECREF(o);
        return -1;
    }
    out->ptr = (uint8_t *)t;
    out->len = (size_t)tn;
    out->owned = false;
    a->bytes += (size_t)tn;
    return 0;
}

/* Builds record `name`: its C base type from `spec`, then the frozen dataclass from
   `src`, which subclasses it. */
static int aw_make_record(PyObject *mod, const char *modname, PyType_Spec *spec, const char *src, const char *name,
                          PyObject **cls, PyTypeObject **base) {
    int rc = -1;
    PyObject *b = NULL, *d = NULL, *n = NULL, *r = NULL, *c;
    if (!(b = PyType_FromSpec(spec))) goto out;
    /* The annotations are real types (string ones make dataclasses look the module up in
       sys.modules, where it isn't yet): run with the module's names, enums and earlier records. */
    if (!(d = PyDict_Copy(PyModule_GetDict(mod))) || !(n = PyUnicode_FromString(modname))) goto out;
    if (PyDict_SetItemString(d, "__name__", n) < 0 || PyDict_SetItemString(d, "_base", b) < 0 ||
        PyDict_SetItemString(d, "__builtins__", PyEval_GetBuiltins()) < 0)
        goto out;
    /* Compile, then run: PyRun_String isn't in the stable ABI. */
    {
        PyObject *code = Py_CompileString(src, modname, Py_file_input);
        if (!code) goto out;
        r = PyEval_EvalCode(code, d, d);
        Py_DECREF(code);
        if (!r) goto out;
    }
    if (!(c = PyDict_GetItemString(d, name))) {
        PyErr_Format(PyExc_SystemError, "record %s wasn't defined", name);
        goto out;
    }
    if (PyModule_AddObjectRef(mod, name, c) < 0) goto out;
    *cls = Py_NewRef(c);
    *base = (PyTypeObject *)b;
    b = NULL;
    rc = 0;
out:
    Py_XDECREF(b);
    Py_XDECREF(d);
    Py_XDECREF(n);
    Py_XDECREF(r);
    return rc;
}

/* A returned enum value as its member. `where` names the function for a top-level result. */
static PyObject *aw_enum_out(aw_enum *e, const char *where, long long v) {
    int err;
    PyObject *m = aw_enum_member(e, v, &err);
    if (m) return Py_NewRef(m);
    if (err) return NULL;
    if (where)
        PyErr_Format(PyExc_ValueError, "%s returned %lld, which isn't a valid %s", where, v, e->name);
    else
        PyErr_Format(PyExc_ValueError, "a returned %s was %lld, which isn't a valid %s", e->name, v, e->name);
    return NULL;
}

/* Why a call failed (`AwError` in the shim crate). */
typedef struct {
    aw_buf msg;
    aw_buf file;
    uint32_t line;
} aw_error;

typedef void (*aw_free_fn)(aw_buf);

static PyObject *aw_RustPanic, *aw_GoPanic, *aw_NativeError;

/* ---- Arrays (NumPy) ------------------------------------------------------------------------
   An N-dimensional C-contiguous array of numbers. A parameter points at the caller's memory
   (no copy); a result's memory is handed to the NumPy array, and freed with it through `free`
   (`bytes` and `align` are what a Rust shim needs to free what it allocated). */
#define AW_MAX_DIMS 8
typedef struct {
    void *ptr;
    size_t ndim;
    size_t shape[AW_MAX_DIMS];
    size_t bytes;
    size_t align;
} aw_array;
typedef void (*aw_array_free_fn)(void *ptr, size_t bytes, size_t align);

static void aw_array_free_c(void *p, size_t bytes, size_t align) {
    (void)bytes;
    (void)align;
    free(p);
}
static void aw_array_free_pymem(void *p, size_t bytes, size_t align) {
    (void)bytes;
    (void)align;
    PyMem_Free(p);
}

/* The numpy module, imported once; NULL (no exception) if it isn't installed. */
static PyObject *aw_numpy_mod;
static int aw_numpy_tried;
static PyObject *aw_numpy(void) {
    if (!aw_numpy_tried) {
        aw_numpy_tried = 1;
        aw_numpy_mod = PyImport_ImportModule("numpy");
        if (!aw_numpy_mod) PyErr_Clear();
    }
    return aw_numpy_mod;
}

/* The struct-module letter for a number: 'f', 'd', 'b', 'H', '?', ... */
static char aw_array_letter(char kind, size_t size) {
    return kind == 'b' ? '?' : aw_num_letter(kind, size);
}

/* What an array argument needs, for messages: "float32" and its letter. */
static const char *aw_array_need(char kind, size_t size) {
    return kind == 'b' ? "bool" : aw_num_name(kind, size);
}

/* An array argument: `kind` 'i', 'u', 'f' or 'b' (bool), `size` bytes per item, `ndim` dimensions
   (-1 for any), `writable` for an array the function writes into. Takes a NumPy array or any
   buffer of exactly that item type, an object with `__dlpack__` (a PyTorch tensor on the CPU),
   or, for a read-only array when NumPy is installed, a nested list. Read-only arrays that aren't
   contiguous or aligned are copied for the call; a writable one must be both. -1 with an
   exception on failure. */
static int aw_array_in(PyObject *o, const char *fn, const char *path, char kind, size_t size, int ndim,
                       int writable, aw_arena *a, aw_array *out) {
    const char *need = aw_array_need(kind, size);
    char letter = aw_array_letter(kind, size);
    if (PyUnicode_Check(o) || PyBytes_Check(o)) {
        PyErr_Format(PyExc_TypeError, "%s() argument '%s' must be an array of %s, not %.100s", fn, path, need,
                     AW_TNAME(Py_TYPE(o)));
        return -1;
    }
    if (!PyObject_CheckBuffer(o)) {
        PyObject *np = aw_numpy();
        PyObject *conv = NULL;
        int dl = PyObject_HasAttrString(o, "__dlpack__");
        if (dl && PyObject_HasAttrString(o, "__dlpack_device__")) {
            /* A tensor on a GPU: its memory isn't the CPU's, so native code can't read it. DLPack
               device types: 1 CPU, 3 CUDA host memory (CPU-readable); 2 CUDA, 4 OpenCL, 7 Vulkan,
               8 Metal, 10 ROCm, ... */
            PyObject *dev = PyObject_CallMethod(o, "__dlpack_device__", NULL);
            long type = -1, id = 0;
            if (dev && PyTuple_Check(dev) && PyTuple_Size(dev) == 2) {
                type = PyLong_AsLong(PyTuple_GetItem(dev, 0));
                id = PyLong_AsLong(PyTuple_GetItem(dev, 1));
            }
            Py_XDECREF(dev);
            PyErr_Clear();
            if (type != -1 && type != 1 && type != 3) {
                const char *where = type == 2 ? "a CUDA GPU" : type == 10 ? "a ROCm GPU" : type == 8 ? "a Metal GPU"
                                                                                                  : "a device";
                PyErr_Format(PyExc_TypeError,
                             "%s() argument '%s' is on %s (DLPack device %ld:%ld); Antweft's arrays are CPU memory, "
                             "so pass a CPU copy (`t.cpu()` for a PyTorch tensor)",
                             fn, path, where, type, id);
                return -1;
            }
        }
        if (np && dl) {
            conv = PyObject_CallMethod(np, "from_dlpack", "O", o);
        } else if (np && !writable && PySequence_Check(o)) {
            conv = PyObject_CallMethod(np, "ascontiguousarray", "Os", o, need);
        } else {
            PyErr_Format(PyExc_TypeError,
                         "%s() argument '%s' must be an array of %s (a NumPy array or another buffer%s), not %.100s",
                         fn, path, need, np ? "" : "; install numpy to pass lists or tensors", AW_TNAME(Py_TYPE(o)));
            return -1;
        }
        if (!conv) {
            /* Say which argument it was, keeping NumPy's reason. */
#if PY_VERSION_HEX >= 0x030C0000 && (!defined(Py_LIMITED_API) || Py_LIMITED_API >= 0x030C0000)
            PyObject *v = PyErr_GetRaisedException();
#else
            PyObject *t, *v, *tb;
            PyErr_Fetch(&t, &v, &tb);
            Py_XDECREF(t);
            Py_XDECREF(tb);
#endif
            PyObject *why = v ? PyObject_Str(v) : NULL;
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' can't be read as an array of %s: %S", fn, path, need,
                         why ? why : Py_None);
            Py_XDECREF(why);
            Py_XDECREF(v);
            return -1;
        }
        if (aw_hold(a, 1, conv) < 0) {
            Py_DECREF(conv);
            return -1;
        }
        o = conv;
    }
    Py_buffer *v = aw_pin(a, o, writable ? PyBUF_RECORDS : PyBUF_RECORDS_RO);
    if (!v) {
        if (writable && (PyErr_ExceptionMatches(PyExc_BufferError) || PyErr_ExceptionMatches(PyExc_ValueError))) {
            PyErr_Clear();
            PyErr_Format(PyExc_TypeError,
                         "%s() argument '%s' must be a writable array of %s: the function writes into it", fn,
                         path, need);
        }
        return -1;
    }
    const char *fmt = v->format ? v->format : "B";
    int native = 1;
    char got;
    if (kind == 'b') {
        const char *f = fmt;
        if (*f == '@' || *f == '=' || *f == '<' || *f == '>' || *f == '!') f++;
        got = (f[0] == '?' && !f[1]) ? 'b' : 0;
    } else {
        got = aw_format_kind(v->format, &native);
    }
    if (got != kind || (size_t)v->itemsize != size) {
        if (got && got != 'b')
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' is an array of %s ('%s'); it needs %s ('%c')", fn,
                         path, aw_num_name(got, (size_t)v->itemsize), fmt, need, letter);
        else
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' is an array of format '%.50s'; it needs %s ('%c')",
                         fn, path, fmt, need, letter);
        return -1;
    }
    if (!native) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' is an array of %s in the other byte order ('%s'); it needs the machine's",
                     fn, path, need, fmt);
        return -1;
    }
    if ((ndim >= 0 && v->ndim != ndim) || v->ndim > AW_MAX_DIMS) {
        if (ndim >= 0)
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' has %d dimension%s; it needs %d", fn, path, v->ndim,
                         v->ndim == 1 ? "" : "s", ndim);
        else
            PyErr_Format(PyExc_TypeError, "%s() argument '%s' has %d dimensions; at most %d can cross", fn, path,
                         v->ndim, AW_MAX_DIMS);
        return -1;
    }
    out->ndim = (size_t)v->ndim;
    for (int k = 0; k < v->ndim; k++) out->shape[k] = (size_t)v->shape[k];
    if (v->ndim == 0) out->ndim = 0;
    out->bytes = (size_t)v->len;
    out->align = size;
    a->bytes += (size_t)v->len;
    int contiguous = PyBuffer_IsContiguous(v, 'C');
    if (contiguous && (uintptr_t)v->buf % size == 0) {
        out->ptr = v->buf;
        return 0;
    }
    if (writable) {
        PyErr_Format(PyExc_TypeError,
                     "%s() argument '%s' isn't one contiguous, aligned block, so the function can't write into "
                     "it; pass numpy.ascontiguousarray(...) and use that",
                     fn, path);
        return -1;
    }
    /* A slice, a transposed view or a misaligned buffer: a contiguous copy for the call. */
    void *p = aw_alloc(a, (size_t)v->len);
    if (!p) return -1;
    if (PyBuffer_ToContiguous(p, v, v->len, 'C') < 0) return -1;
    out->ptr = p;
    return 0;
}

/* A dimension's size, checked against what the function names it: a fixed size, or a parameter
   another array (or the caller) already set. */
static int aw_dim_fixed(const aw_array *x, size_t axis, size_t want, const char *fn, const char *path) {
    if (x->shape[axis] == want) return 0;
    PyErr_Format(PyExc_ValueError, "%s() argument '%s' has %zu along axis %zu; it needs %zu", fn, path,
                 x->shape[axis], axis, want);
    return -1;
}
static int aw_dim_param(const aw_array *x, size_t axis, unsigned long long *slot, int *set, unsigned long long max,
                        const char *fn, const char *path, const char *dim, const char *from) {
    unsigned long long n = (unsigned long long)x->shape[axis];
    if (!*set) {
        if (n > max) {
            PyErr_Format(PyExc_OverflowError, "%s() argument '%s' has %llu along axis %zu, too many for `%s`", fn,
                         path, n, axis, dim);
            return -1;
        }
        *slot = n;
        *set = 1;
        return 0;
    }
    if (*slot == n) return 0;
    PyErr_Format(PyExc_ValueError, "%s() argument '%s' has %llu along axis %zu, but `%s` is %llu (from %s)", fn,
                 path, n, axis, dim, *slot, from);
    return -1;
}

/* A result's memory, owned until the NumPy array (or memoryview) made from it is gone. */
typedef struct {
    PyObject_HEAD
    void *ptr;
    int ndim;
    Py_ssize_t shape[AW_MAX_DIMS];
    Py_ssize_t strides[AW_MAX_DIMS];
    Py_ssize_t itemsize, len;
    char format[2];
    size_t bytes, align;
    aw_array_free_fn free;
} aw_ndowner;

static char aw_nd_empty[16];

static int aw_nd_getbuffer(PyObject *self, Py_buffer *view, int flags) {
    aw_ndowner *o = (aw_ndowner *)self;
    view->buf = o->ptr ? o->ptr : (void *)aw_nd_empty;
    view->obj = Py_NewRef(self);
    view->len = o->len;
    view->readonly = 0;
    view->itemsize = o->itemsize;
    view->format = (flags & PyBUF_FORMAT) ? o->format : NULL;
    view->ndim = o->ndim;
    view->shape = (flags & PyBUF_ND) == PyBUF_ND ? o->shape : NULL;
    view->strides = (flags & PyBUF_STRIDES) == PyBUF_STRIDES ? o->strides : NULL;
    view->suboffsets = NULL;
    view->internal = NULL;
    if (!view->shape) view->ndim = 1;
    return 0;
}

static void aw_nd_dealloc(PyObject *self) {
    aw_ndowner *o = (aw_ndowner *)self;
    PyTypeObject *tp = Py_TYPE(self);
    if (o->ptr && o->free) o->free(o->ptr, o->bytes, o->align);
    freefunc tp_free = (freefunc)PyType_GetSlot(tp, Py_tp_free);
    tp_free(self);
    Py_DECREF(tp);
}

static PyType_Slot aw_nd_slots[] = {
    {Py_bf_getbuffer, (void *)aw_nd_getbuffer},
    {Py_tp_dealloc, (void *)aw_nd_dealloc},
    {0, NULL},
};
static PyType_Spec aw_nd_spec = {"antweft.NativeArray", sizeof(aw_ndowner), 0, Py_TPFLAGS_DEFAULT, aw_nd_slots};
static PyObject *aw_nd_type;

/* A result array: a NumPy array over the native memory when NumPy is installed, otherwise a
   memoryview. `free` frees `r->ptr` when it's no longer used (NULL: the memory isn't ours, so
   it is copied first). The memory is freed here on failure. */
static PyObject *aw_array_out(const aw_array *r, char kind, size_t size, aw_array_free_fn free_, const char *where) {
    size_t total = 1;
    int overflow = 0;
    for (size_t k = 0; k < r->ndim; k++) {
        if (r->shape[k] && total > (size_t)PY_SSIZE_T_MAX / r->shape[k]) overflow = 1;
        total *= r->shape[k];
    }
    if (overflow || (size && total > (size_t)PY_SSIZE_T_MAX / size) || r->ndim > AW_MAX_DIMS) {
        if (r->ptr && free_) free_(r->ptr, r->bytes, r->align);
        PyErr_Format(aw_NativeError, "%s returned an array too big to describe", where);
        return NULL;
    }
    size_t len = total * size;
    if (!r->ptr && len) {
        PyErr_Format(aw_NativeError, "%s returned NULL for an array of %zu items", where, total);
        return NULL;
    }
    void *ptr = r->ptr;
    if (ptr && !free_) {
        /* Not ours to keep: a copy the array owns. */
        void *c = PyMem_Malloc(len ? len : 1);
        if (!c) return PyErr_NoMemory();
        memcpy(c, ptr, len);
        ptr = c;
        free_ = aw_array_free_pymem;
    }
    if (!aw_nd_type && !(aw_nd_type = PyType_FromSpec(&aw_nd_spec))) {
        if (ptr && free_) free_(ptr, r->bytes, r->align);
        return NULL;
    }
    aw_ndowner *o = PyObject_New(aw_ndowner, (PyTypeObject *)aw_nd_type);
    if (!o) {
        if (ptr && free_) free_(ptr, r->bytes, r->align);
        return NULL;
    }
    o->ptr = ptr;
    o->free = free_;
    o->bytes = r->bytes;
    o->align = r->align;
    o->ndim = (int)r->ndim;
    o->itemsize = (Py_ssize_t)size;
    o->len = (Py_ssize_t)len;
    o->format[0] = aw_array_letter(kind, size);
    o->format[1] = 0;
    Py_ssize_t stride = (Py_ssize_t)size;
    for (int k = o->ndim; k-- > 0;) {
        o->shape[k] = (Py_ssize_t)r->shape[k];
        o->strides[k] = stride;
        stride *= (Py_ssize_t)r->shape[k];
    }
    PyObject *np = aw_numpy();
    PyObject *res = np ? PyObject_CallMethod(np, "asarray", "O", (PyObject *)o)
                       : PyMemoryView_FromObject((PyObject *)o);
    Py_DECREF(o);
    return res;
}

static PyObject *aw_Panic; /* RustPanic or GoPanic: this module's language */

/* A crash in native code can't be caught, but it can be named. Each call records the native function it enters; if the process then crashes,
   one line naming it is printed before faulthandler's Python traceback. A single variable for
   all threads, written atomically: while the GIL is released it names the function most
   recently entered. */
#if defined(_MSC_VER) && !defined(__clang__)
/* MSVC (an ejected build): an aligned pointer-sized volatile access is atomic on x64 and arm64. */
static const char *volatile aw_current;
#define aw_set_current(f) (aw_current = (f))
#define aw_get_current() (aw_current)
#else
static const char *aw_current;
#define aw_set_current(f) __atomic_store_n(&aw_current, (f), __ATOMIC_RELAXED)
#define aw_get_current() __atomic_load_n(&aw_current, __ATOMIC_RELAXED)
#endif

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <io.h>
#define aw_write(s, n) _write(2, (s), (unsigned)(n))
#else
#include <signal.h>
#include <unistd.h>
#define aw_write(s, n) ((void)!write(2, (s), (n)))
#endif

static void aw_name_crash(void) {
    const char *f = aw_get_current();
    if (!f) return;
    static const char pre[] = "\nantweft: the crash happened in native code, inside ";
    aw_write(pre, sizeof pre - 1);
    aw_write(f, strlen(f));
    aw_write("\n", 1);
}

#ifdef _WIN32
static LONG WINAPI aw_on_crash(EXCEPTION_POINTERS *info) {
    switch (info->ExceptionRecord->ExceptionCode) {
    case EXCEPTION_ACCESS_VIOLATION:
    case EXCEPTION_ILLEGAL_INSTRUCTION:
    case EXCEPTION_INT_DIVIDE_BY_ZERO:
    case EXCEPTION_STACK_OVERFLOW:
    case EXCEPTION_IN_PAGE_ERROR:
        aw_name_crash();
    }
    return EXCEPTION_CONTINUE_SEARCH; /* faulthandler (or Windows) handles it next */
}

/* Not under AddressSanitizer: it maps its shadow memory by catching access violations, and a
   handler ahead of it (instrumented itself) would fault again inside; ASan names crashes itself. */
#if defined(__SANITIZE_ADDRESS__)
#define AW_ASAN 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define AW_ASAN 1
#endif
#endif
#ifdef AW_ASAN
static void aw_install_crash_names(void) { (void)aw_on_crash; }
#else
static void aw_install_crash_names(void) { AddVectoredExceptionHandler(1, aw_on_crash); }
#endif
#else
static const int aw_signals[] = {SIGSEGV, SIGBUS, SIGFPE, SIGILL, SIGABRT};
static struct sigaction aw_previous[5];

static void aw_on_crash(int sig) {
    aw_name_crash();
    /* Hand the signal to whoever had it before (faulthandler, or the default action). */
    for (int i = 0; i < 5; i++)
        if (aw_signals[i] == sig) sigaction(sig, &aw_previous[i], NULL);
    raise(sig);
}

static void aw_install_crash_names(void) {
    for (int i = 0; i < 5; i++) {
        struct sigaction sa;
        memset(&sa, 0, sizeof sa);
        sa.sa_handler = aw_on_crash;
        sigemptyset(&sa.sa_mask);
        sa.sa_flags = SA_ONSTACK; /* faulthandler's alternate stack, for stack overflows */
        sigaction(aw_signals[i], &sa, &aw_previous[i]);
    }
}
#endif

static PyObject *aw_text(aw_buf b) {
    return PyUnicode_DecodeUTF8((const char *)b.ptr, (Py_ssize_t)b.len, "replace");
}

/* Status 1 (panic) raises antweft.RustPanic(message, file, line); status 2 (Err) raises
   antweft.NativeError(message). Frees what Rust allocated either way. */
static void aw_fail(int32_t rc, aw_error *e, aw_free_fn free_buf, const char *where) {
    if (rc != 1 && rc != 2) {
        PyErr_Format(PyExc_SystemError, "%s returned unknown status %d", where, (int)rc);
        return;
    }
    PyObject *exc = NULL;
    PyObject *msg = aw_text(e->msg);
    if (msg && rc == 1) {
        PyObject *file = e->file.len ? aw_text(e->file) : Py_NewRef(Py_None);
        PyObject *line = e->line ? PyLong_FromUnsignedLong(e->line) : Py_NewRef(Py_None);
        if (file && line) exc = PyObject_CallFunctionObjArgs(aw_Panic, msg, file, line, NULL);
        Py_XDECREF(file);
        Py_XDECREF(line);
    } else if (msg) {
        exc = PyObject_CallOneArg(aw_NativeError, msg);
    }
    Py_XDECREF(msg);
    free_buf(e->msg);
    free_buf(e->file);
    if (exc) {
        PyErr_SetObject((PyObject *)Py_TYPE(exc), exc);
        Py_DECREF(exc);
    }
}
"#;

/// Finds the one Go library next to this extension, loads it once and never unloads it (Go
/// can't be unloaded), and looks up symbols in it.
pub(super) const GO_LOADER: &str = r#"
#ifdef _WIN32
#include <windows.h>
#define AW_GO_LIB L"" AW_GO_STEM ".dll"
#else
#include <dlfcn.h>
#ifdef __APPLE__
#define AW_GO_LIB "lib" AW_GO_STEM ".dylib"
#else
#define AW_GO_LIB "lib" AW_GO_STEM ".so"
#endif
#endif

static void *aw_go_lib;

/* The library sits next to this extension. Find our own file from an address inside it:
   __file__ isn't set yet during init. */
static int aw_go_load(void) {
    if (aw_go_lib) return 0;
#ifdef _WIN32
    HMODULE self = NULL;
    wchar_t path[32768];
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            (LPCWSTR)(void *)&aw_go_load, &self)) {
        PyErr_SetString(PyExc_ImportError, "antweft: can't find this module's own file");
        return -1;
    }
    DWORD n = GetModuleFileNameW(self, path, 32768);
    wchar_t *slash = wcsrchr(path, L'\\');
    if (!n || !slash || (size_t)(slash - path) + 1 + wcslen(AW_GO_LIB) + 1 > 32768) {
        PyErr_SetString(PyExc_ImportError, "antweft: can't find this module's own folder");
        return -1;
    }
    wcscpy(slash + 1, AW_GO_LIB);
    aw_go_lib = (void *)LoadLibraryExW(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH);
    if (!aw_go_lib) {
        PyErr_Format(PyExc_ImportError, "antweft: can't load the Go library %ls (error %lu)", path,
                     (unsigned long)GetLastError());
        return -1;
    }
#else
    Dl_info info;
    if (!dladdr((void *)&aw_go_load, &info) || !info.dli_fname) {
        PyErr_SetString(PyExc_ImportError, "antweft: can't find this module's own file");
        return -1;
    }
    const char *slash = strrchr(info.dli_fname, '/');
    size_t dir = slash ? (size_t)(slash - info.dli_fname) : 0;
    char path[4096];
    if (dir + 1 + sizeof AW_GO_LIB > sizeof path) {
        PyErr_SetString(PyExc_ImportError, "antweft: this module's folder path is too long");
        return -1;
    }
    memcpy(path, info.dli_fname, dir);
    path[dir] = '/';
    memcpy(path + dir + 1, AW_GO_LIB, sizeof AW_GO_LIB);
    aw_go_lib = dlopen(path, RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE);
    if (!aw_go_lib) {
        PyErr_Format(PyExc_ImportError, "antweft: can't load the Go library: %s", dlerror());
        return -1;
    }
#endif
    return 0;
}

/* Fills the function pointer at `slot` with `name` from the Go library. */
static int aw_go_bind(void *slot, const char *name) {
#ifdef _WIN32
    FARPROC p = GetProcAddress((HMODULE)aw_go_lib, name);
#else
    void *p = dlsym(aw_go_lib, name);
#endif
    if (!p) {
        PyErr_Format(PyExc_ImportError, "antweft: the Go library has no %s; run `antweft clean` and try again", name);
        return -1;
    }
    memcpy(slot, &p, sizeof p);
    return 0;
}
"#;
