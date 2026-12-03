#pragma once
#include <cstdint>
#include <string>

class Square {
public:
    explicit Square(double side);
    double area() const;
private:
    double s_;
};
