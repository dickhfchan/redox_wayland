// A library with thread-locals, built several times (libdlopen-tls-1.so, -2.so, ...) with another
// LIB_ID, for dlopen-tls-test, dlopen-fail-test and thread-leak-test
static __thread long id = LIB_ID;
static __thread long count;
// Returns the initialised thread-local, and how often this thread has called
long tls_touch(long *calls) {
#ifdef PAD
    static __thread volatile char pad[PAD]; // to see whether it is freed
    pad[0] = 1;
#endif
    *calls = ++count;
    return id;
}
