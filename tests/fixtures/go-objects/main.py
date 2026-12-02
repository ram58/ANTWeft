import threading
import time

import antweft
import bank
from bank import Account, Ledger


def expect(exc, f, *args, **kw):
    try:
        f(*args, **kw)
    except exc as e:
        print(f"{type(e).__name__}: {e}")
    else:
        print(f"no {exc.__name__}!")


a = Account("ada", 10)
print(a.Deposit(5), a.Withdraw(3), a.Balance(), a.History(), a.Name(), bank.Created())
b = Account(owner="bob", opening=7)
print(a.Absorb(b), b.Balance(), bank.Total(a, b), bank.Peek(a))
t = a.Twin()
print(type(t).__name__, t.Name(), t.Balance(), a.Sibling("cy").Name(), a.Sibling(""))
print(bank.Lookup("dee").Balance(), bank.Lookup("nobody"))
led = bank.EmptyLedger()
print(led.Add("x"), led.Add("y"), type(led).__name__)

shared = Account("many", 0)
threads = [threading.Thread(target=lambda: [shared.Deposit(1) for _ in range(20_000)]) for _ in range(8)]
for th in threads:
    th.start()
for th in threads:
    th.join()
print("threads:", shared.Balance())

busy = Account("busy", 3)
th = threading.Thread(target=busy.Slow, args=(800,))
th.start()
time.sleep(0.2)
busy.close()
th.join()
print("closed while running, then it returned")

with Account("tmp", 1) as w:
    w.Deposit(1)
expect(ValueError, w.Balance)
expect(antweft.NativeError, a.Withdraw, 10_000)
expect(antweft.GoPanic, a.Crash, 100)
print("after a panic:", a.Balance())
expect(ValueError, a.Absorb, a)
expect(TypeError, bank.Total, a, 3)
expect(TypeError, a.Absorb, led)
expect(TypeError, Ledger)
expect(antweft.NativeError, bank.Fails)
print("still works:", Account("z", 4).Balance())
