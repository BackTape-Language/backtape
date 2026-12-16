// The C++ library: vector, string, map, lambdas, templates, classes and streams.
#include <algorithm>
#include <cstdio>
#include <iostream>
#include <map>
#include <numeric>
#include <string>
#include <unordered_map>
#include <vector>

struct P {
    int x = 0;
    double w = 1.5;
    int twice() const { return x * 2; }
};

class Stack {
  public:
    Stack() : total(0) {}
    Stack(int first) : total(first) { items.push_back(first); }
    void push(int v) {
        items.push_back(v);
        total += v;
    }
    int pop() {
        int top = items.back();
        items.pop_back();
        total -= top;
        return top;
    }
    bool empty() const { return items.empty(); }
    int sum() const { return total; }

  private:
    std::vector<int> items;
    int total;
};

enum class Kind { Add, Mul };

namespace math {
int apply(Kind k, int a, int b) {
    switch (k) {
    case Kind::Add:
        return a + b;
    case Kind::Mul:
        return a * b;
    }
    return 0;
}
}  // namespace math

template <class T>
T biggest(const std::vector<T> &v) {
    T b = v[0];
    for (const T &a : v)
        if (a > b) b = a;
    return b;
}

void bump(std::vector<int> &v) {
    for (auto &x : v) x++;
}

std::vector<int> bumped(std::vector<int> v) {
    bump(v);
    return v;
}

int main() {
    std::vector<int> v{3, 9, 2, 7};
    std::vector<int> w = v;
    w.push_back(100);
    std::vector<int> u = bumped(v);
    std::cout << v.size() << " " << w.size() << " " << v[0] << " " << u[0] << std::endl;
    bump(v);
    std::cout << biggest(v) << " " << biggest(std::vector<std::string>{"ape", "bee"}) << "\n";

    std::string s = "ab";
    s += "c";
    s += 'd';
    std::string t = s;
    t[0] = 'z';
    std::cout << s << " " << t << " " << s.size() << " " << s.substr(1, 2) << " " << s[1] << "\n";
    if (s.find("cd") != std::string::npos) std::cout << "found at " << s.find("cd") << "\n";
    std::cout << (s < t) << " " << std::to_string(42) + "!" << "\n";

    std::map<std::string, int> m;
    for (const std::string &word : {std::string("hiss"), std::string("hum"), std::string("hiss")}) m[word]++;
    m["wow"] += 5;
    for (auto &[k, n] : m) std::cout << k << "=" << n << " ";
    std::cout << m.size() << " " << m.count("hum") << " " << m.count("no") << "\n";
    if (m.find("hum") != m.end()) m.erase("hum");
    for (const auto &kv : m) std::cout << kv.first << ":" << kv.second << " ";
    std::cout << "\n";
    std::unordered_map<int, int> squares;
    for (int i = 0; i < 5; i++) squares[i] = i * i;
    std::cout << squares[3] + squares.at(4) << "\n";

    std::sort(v.begin(), v.end());
    for (int x : v) std::cout << x << " ";
    std::sort(v.begin(), v.end(), [](int a, int b) { return a > b; });
    for (int x : v) std::cout << x << " ";
    std::reverse(v.begin(), v.end());
    std::cout << v.front() << v.back() << " " << std::accumulate(v.begin(), v.end(), 0) << "\n";

    int base = 10;
    auto add = [base](int k) { return k + base; };
    std::cout << add(5) << " " << std::max(3, add(1)) << " " << std::abs(-4) << "\n";

    P p{4, 2.5};
    P q = p;
    q.x = 9;
    std::vector<P> ps;
    ps.push_back(p);
    ps.push_back(q);
    ps[0].x += 100;
    std::cout << p.x << " " << q.twice() << " " << ps[0].x << " " << ps[1].x << " " << p.w << "\n";
    P &first = ps[0];
    first = q;
    std::cout << ps[0].x << "\n";

    Stack st(3);
    st.push(4);
    st.push(5);
    Stack copy = st;
    copy.pop();
    std::cout << st.sum() << " " << copy.sum() << " " << st.empty() << "\n";

    std::cout << math::apply(Kind::Add, 2, 3) << math::apply(Kind::Mul, 2, 3) << "\n";
    std::vector<std::vector<int>> grid(3, std::vector<int>(4, 0));
    grid[1][2] = 5;
    std::cout << grid[0][2] << grid[1][2] << " " << grid.size() << grid[0].size() << "\n";
    std::cout << 0.1 + 0.2 << " " << 1e20 << " " << 1234567.0 << " " << 1.0 / 3 << " " << 100.0 << " " << -2.5e-7 << "\n";
    unsigned long long big = 18446744073709551615ULL;
    long long neg = -7;
    std::cout << big << " " << neg / 2 << " " << neg % 2 << " " << (neg >> 1) << "\n";
    bool yes = v.size() > 2 && !v.empty();
    std::cout << yes << " " << (yes ? "y" : "n") << std::endl;
    printf("%s %d %5.2f|\n", s.c_str(), p.twice(), p.w);
    std::cerr << "to stderr\n";
    return 0;
}
