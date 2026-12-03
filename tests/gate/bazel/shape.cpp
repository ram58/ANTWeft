#include "shape.hpp"

Square::Square(double side) : s_(side) {}
double Square::area() const { return s_ * s_; }
