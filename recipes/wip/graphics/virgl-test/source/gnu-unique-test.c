// ld.so aborted on a symbol with the binding STB_GNU_UNIQUE. g++ gives it to the statics of
// templates and inline functions, so numpy's main module could not be loaded.
#ifdef LIB

__asm__(".type unique_value, @gnu_unique_object\n"
        ".globl unique_value\n"
        ".data\n.balign 4\n.size unique_value, 4\nunique_value: .long 42\n.text\n");
extern int unique_value;
int *unique_address(void) { return &unique_value; }
#else
#include <dlfcn.h>
#include <stdio.h>

int main(void) {
    const char *path = "/usr/lib/dlopen-tls-test/libgnu-unique.so";
    void *lib = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        printf("gnu-unique: FAIL (%s)\n", dlerror());
        return 1;
    }
    int *(*address)(void) = (int *(*)(void))dlsym(lib, "unique_address");
    int *found = dlsym(lib, "unique_value");
    int ok = address && found && address() == found && *found == 42;
    printf("gnu-unique: %s\n", ok ? "OK" : "FAIL");
    return !ok;
}
#endif
