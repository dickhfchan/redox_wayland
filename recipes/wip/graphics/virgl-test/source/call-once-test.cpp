// std::call_once from several threads, also nested. libstdc++ without TLS kept
// one lock for all flags while it waited for a flag, so two threads could wait
// for each other: rustc hung in LLVM that way.
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <mutex>
#include <stdexcept>
#include <thread>
#include <vector>

static int failed;

static void check(const char *what, bool ok) {
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    fflush(stdout);
    failed += !ok;
}

// The other thread waits for `outer` while this one starts `inner` inside it
static void nested_while_another_waits() {
    static std::once_flag outer, inner;
    std::atomic<bool> started{false};
    std::atomic<int> outer_runs{0}, inner_runs{0};
    auto run = [&] {
        std::call_once(outer, [&] {
            started = true;
            std::this_thread::sleep_for(std::chrono::milliseconds(300));
            std::call_once(inner, [&] { inner_runs++; });
            outer_runs++;
        });
    };
    std::thread first(run);
    while (!started) std::this_thread::yield();
    std::thread second(run);
    first.join();
    second.join();
    check("nested, while another thread waits", outer_runs == 1 && inner_runs == 1);
}

static void other_flag_is_not_blocked() {
    static std::once_flag slow, fast;
    std::atomic<bool> started{false}, end{false}, waited{false};
    std::thread first([&] {
        std::call_once(slow, [&] { started = true; while (!end) std::this_thread::yield(); });
    });
    while (!started) std::this_thread::yield();
    std::thread second([&] { std::call_once(slow, [] {}); waited = true; });
    std::this_thread::sleep_for(std::chrono::milliseconds(100));
    bool ran = false;
    std::call_once(fast, [&] { ran = true; });
    check("another flag, while a thread waits", ran && !waited);
    end = true;
    first.join();
    second.join();
}

static void arguments() {
    std::once_flag flag;
    int sum = 0;
    std::string text(100, 'x');
    auto add = [&](int a, int b, const std::string &s) { sum += a + b + (int)s.size(); };
    std::call_once(flag, add, 1, 2, text);
    std::call_once(flag, add, 1, 2, text);
    check("arguments, and only once", sum == 103);
}

static void deep(int n, std::vector<int> &order) {
    if (n == 0) return;
    std::once_flag flag;
    std::call_once(flag, [&] { deep(n - 1, order); order.push_back(n); });
}

static void race() {
    std::atomic<int> wrong{0};
    for (int round = 0; round < 200; round++) {
        std::once_flag flags[8];
        int count[8] = {};
        std::vector<std::thread> threads;
        for (int t = 0; t < 6; t++)
            threads.emplace_back([&, t] {
                for (int i = 0; i < 8; i++) {
                    int k = (i + t) % 8;
                    std::call_once(flags[k], [&, k] {
                        count[k]++;
                        if (k) std::call_once(flags[k - 1], [&, k] { count[k - 1]++; });
                    });
                    if (count[k] != 1) wrong++;
                }
            });
        for (auto &t : threads) t.join();
        for (int c : count) wrong += c != 1;
    }
    check("6 threads, 8 nested flags, 200 rounds", wrong == 0);
}

int main() {
    // A deadlock is a failure, not a test that never ends
    std::thread([] {
        std::this_thread::sleep_for(std::chrono::seconds(20));
        printf("FAIL call-once-test hangs\n");
        fflush(stdout);
        _Exit(1);
    }).detach();
    arguments();
    std::vector<int> order;
    deep(5, order);
    check("nested in one thread", order == std::vector<int>({1, 2, 3, 4, 5}));
    nested_while_another_waits();
    other_flag_is_not_blocked();
    race();
    printf("call-once-test %s\n", failed ? "FAILED" : "OK");
    fflush(stdout);
    _Exit(failed != 0);
}
