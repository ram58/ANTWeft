/* C asks Python for prices: price_of is a Python function marked @antweft.export. */
double price_of(const char *item);

double total(void) {
    return 2 * price_of("tea") + price_of("jam");
}
