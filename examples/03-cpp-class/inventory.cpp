#include "inventory.hpp"

Inventory::Inventory(const std::string &name) : name_(name) {}

void Inventory::add(const std::string &item, int64_t count) {
    for (size_t i = 0; i < items_.size(); i++) {
        if (items_[i] == item) {
            counts_[i] += count;
            return;
        }
    }
    items_.push_back(item);
    counts_.push_back(count);
}

int64_t Inventory::count_of(const std::string &item) const {
    for (size_t i = 0; i < items_.size(); i++) {
        if (items_[i] == item) return counts_[i];
    }
    return 0;
}

std::vector<int64_t> Inventory::counts() const { return counts_; }
std::string Inventory::name() const { return name_; }
