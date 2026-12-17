# linux-kpi: a small Linux kernel-API layer for running Linux drivers as
# Redox userspace daemons. First consumer: Broadcom wl (BCM4360).
#
# Host targets (run on the Linux build host, no hardware needed):
#   make compile-check   compile wl's open glue against our headers only
#   make link-check      link glue + Broadcom blob + linux-kpi, run init/exit
#   make test            unit tests (layer, arena, wl control) with coverage
# Redox target (CC = the Redox cross gcc):
#   make redox-lib       $(BUILD)/libwl-kpi.a for the wl-kpid daemon to link

# Broadcom STA sources (the Debian/Ubuntu broadcom-sta package layout)
BCM_SRC ?= /usr/src/broadcom-sta-6.30.223.271
CC ?= cc
AR ?= ar
BUILD ?= build

# Only compiler-provided headers (stddef.h, stdarg.h) and ours: no Linux
# kernel headers may leak into the build. -ffreestanding: no libc headers.
CC_INC := $(shell $(CC) -print-file-name=include)
KPI_CFLAGS := -nostdinc -ffreestanding -Iinclude/freestanding -isystem $(CC_INC) -Iinclude -MMD -MP
BCM_CFLAGS := -I$(BCM_SRC)/src/include -I$(BCM_SRC)/src/common/include \
	-I$(BCM_SRC)/src/wl/sys -I$(BCM_SRC)/src/wl/phy \
	-I$(BCM_SRC)/src/wl/ppr/include -I$(BCM_SRC)/src/shared/bcmwifi/include
WL_CFLAGS := $(KPI_CFLAGS) $(BCM_CFLAGS) -D__KERNEL__ -DMODULE \
	-O2 -fno-strict-aliasing -fno-common -Wno-date-time
# The daemon side (platform backends) is ordinary C with libc headers.
# -idirafter: libc may include the system linux/*.h; ours only supply kpi/*
HOST_CFLAGS := -O2 -g -Wall -Wextra -idirafter include -fno-strict-aliasing -MMD -MP

GLUE := $(BCM_SRC)/src/shared/linux_osl.c $(BCM_SRC)/src/wl/sys/wl_linux.c
GLUE_OBJS := $(patsubst $(BCM_SRC)/src/%.c,$(BUILD)/glue/%.o,$(GLUE))
BLOB := $(BCM_SRC)/lib/wlc_hybrid.o_amd64
KPI_SRCS := $(wildcard src/*.c)
KPI_OBJS := $(patsubst src/%.c,$(BUILD)/kpi/%.o,$(KPI_SRCS))
# wl-specific helpers, built with Broadcom's headers
WL_SRCS := wl/wlctl.c
WL_OBJS := $(patsubst wl/%.c,$(BUILD)/wl/%.o,$(WL_SRCS))
# Platform: POSIX threads/time + the DMA arena (all OSes), plus a PCI and
# network backend: the mock here, pcid + network scheme in the Redox daemon
PLAT_COMMON := platform/posix.c platform/arena.c
PLAT_SRCS := $(PLAT_COMMON) platform/pci_mock.c
PLAT_OBJS := $(patsubst platform/%.c,$(BUILD)/plat/%.o,$(PLAT_SRCS))

.PHONY: compile-check link-check test redox-lib clean
compile-check: $(GLUE_OBJS) $(WL_OBJS)
	@echo "compile-check: OK ($(words $(GLUE_OBJS) $(WL_OBJS)) wl files)"

# wl's events go through wl/wlctl.c, which logs them and calls the original
$(BUILD)/glue/wl/sys/wl_linux.o: WL_CFLAGS += -Dwl_event=wl_event_glue
$(BUILD)/glue/wl/sys/wl_linux.o: Makefile

$(BUILD)/glue/%.o: $(BCM_SRC)/src/%.c
	@mkdir -p $(dir $@)
	$(CC) $(WL_CFLAGS) -c $< -o $@

$(BUILD)/wl/%.o: wl/%.c
	@mkdir -p $(dir $@)
	$(CC) $(WL_CFLAGS) -Wall -c $< -o $@

$(BUILD)/kpi/%.o: src/%.c
	@mkdir -p $(dir $@)
	$(CC) $(KPI_CFLAGS) -O2 -g -Wall -c $< -o $@

$(BUILD)/plat/%.o: platform/%.c
	@mkdir -p $(dir $@)
	$(CC) $(HOST_CFLAGS) -c $< -o $@

$(BUILD)/libkpi.a: $(KPI_OBJS)
	@mkdir -p $(dir $@)
	rm -f $@ && $(AR) rcs $@ $^

# Static, non-PIE: the blob is built for the kernel code model (R_X86_64_32S)
# and must be linked below 2 GiB, as Redox executables are (at 0x400000)
link-check: $(BUILD)/wl-link-test
	$(BUILD)/wl-link-test
	@echo "link-check: OK (wl glue + blob + linux-kpi link and run init/exit)"

$(BUILD)/wl-link-test: $(GLUE_OBJS) $(WL_OBJS) $(BLOB) $(BUILD)/libkpi.a $(PLAT_OBJS) tests/link_main.c
	$(CC) $(HOST_CFLAGS) -static -no-pie -pthread -o $@ tests/link_main.c $(GLUE_OBJS) $(WL_OBJS) \
		$(BLOB) $(BUILD)/libkpi.a $(PLAT_OBJS)

# Everything the Redox daemon links, as one archive (no mock backend)
REDOX_OBJS := $(GLUE_OBJS) $(WL_OBJS) $(KPI_OBJS) $(patsubst platform/%.c,$(BUILD)/plat/%.o,$(PLAT_COMMON))
redox-lib: $(BUILD)/libwl-kpi.a
$(BUILD)/libwl-kpi.a: $(REDOX_OBJS) $(BLOB)
	rm -f $@ && $(AR) rcs $@ $(REDOX_OBJS) $(BLOB)

# Unit tests: layer, arena and wl control built with coverage, against the
# POSIX + mock platform
TEST_SRCS := $(wildcard tests/test_*.c)
COV_SRCS := $(KPI_SRCS) $(WL_SRCS) platform/arena.c
COV_OBJS := $(addprefix $(BUILD)/cov/,$(notdir $(COV_SRCS:.c=.o)))
TEST_OBJS := $(patsubst tests/%.c,$(BUILD)/cov/%.o,$(TEST_SRCS))
MOCK_OBJS := $(BUILD)/plat/posix.o $(BUILD)/plat/pci_mock.o
# Timed waits as on Redox: relibc's condvar clock, late wake-ups (tests/relibc_cond.c)
LIBC_EMU_OBJS := $(BUILD)/cov/relibc_cond.o
LIBC_EMU_LDFLAGS := -Wl,--wrap=pthread_cond_timedwait,--wrap=pthread_cond_clockwait,--wrap=nanosleep
test: $(BUILD)/kpi-tests
	find $(BUILD)/cov -name '*.gcda' -delete
	$(BUILD)/kpi-tests
	@cd $(BUILD)/cov && gcov -n $(notdir $(COV_OBJS)) 2>/dev/null | \
		grep -A1 "^File '\(src\|wl\|platform\)/" | grep -v '^--'

$(BUILD)/kpi-tests: $(COV_OBJS) $(TEST_OBJS) $(MOCK_OBJS) $(LIBC_EMU_OBJS)
	$(CC) --coverage -pthread $(LIBC_EMU_LDFLAGS) -o $@ $^

$(BUILD)/cov/relibc_cond.o: tests/relibc_cond.c
	@mkdir -p $(dir $@)
	$(CC) -O0 -g -Wall -c $< -o $@

$(BUILD)/cov/%.o: src/%.c
	@mkdir -p $(dir $@)
	$(CC) $(KPI_CFLAGS) -O0 -g --coverage -Wall -c $< -o $@

$(BUILD)/cov/wlctl.o: wl/wlctl.c
	@mkdir -p $(dir $@)
	$(CC) $(WL_CFLAGS) -O0 -g --coverage -Wall -c $< -o $@

$(BUILD)/cov/arena.o: platform/arena.c
	@mkdir -p $(dir $@)
	$(CC) $(HOST_CFLAGS) -O0 --coverage -c $< -o $@

$(BUILD)/cov/test_wlctl.o: tests/test_wlctl.c tests/kt.h
	@mkdir -p $(dir $@)
	$(CC) $(WL_CFLAGS) -O0 -g -Wall -c $< -o $@

$(BUILD)/cov/%.o: tests/%.c tests/kt.h
	@mkdir -p $(dir $@)
	$(CC) $(KPI_CFLAGS) -O0 -g -Wall -c $< -o $@

clean:
	rm -rf $(BUILD)

# Header dependencies (from -MMD)
-include $(shell find $(BUILD) -name "*.d" 2>/dev/null)
