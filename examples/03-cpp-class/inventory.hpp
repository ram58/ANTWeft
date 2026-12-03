#pragma once
#include <cstdint>
#include <string>
#include <vector>

/// Items and their counts.
class Inventory {
public:
    explicit Inventory(const std::string &name);
    void add(const std::string &item, int64_t count);
    int64_t count_of(const std::string &item) const;
    std::vector<int64_t> counts() const;
    std::string name() const;

private:
    std::string name_;
    std::vector<std::string> items_;
    std::vector<int64_t> counts_;
};
