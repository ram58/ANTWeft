// Go types with methods become Python classes. Plain Go.
package bank

import (
	"errors"
	"fmt"
	"sync/atomic"
	"time"
)

var created atomic.Int64

// Account has an unexported field, so it's a class (not a record).
type Account struct {
	Owner   string
	balance int64
	history []int64
}

func NewAccount(owner string, opening int64) *Account {
	created.Add(1)
	return &Account{Owner: owner, balance: opening, history: []int64{opening}}
}

func Created() int64 { return created.Load() }

func (a *Account) Deposit(amount int64) int64 {
	a.balance += amount
	a.history = append(a.history, amount)
	return a.balance
}

func (a *Account) Withdraw(amount int64) (int64, error) {
	if amount > a.balance {
		return a.balance, fmt.Errorf("%s has only %d", a.Owner, a.balance)
	}
	a.balance -= amount
	a.history = append(a.history, -amount)
	return a.balance, nil
}

func (a Account) Balance() int64 { return a.balance }

func (a Account) History() []int64 { return append([]int64(nil), a.history...) }

func (a *Account) Name() string { return a.Owner }

func (a *Account) Absorb(other *Account) int64 {
	a.balance += other.balance
	other.balance = 0
	return a.balance
}

func (a *Account) Twin() Account { return Account{Owner: a.Owner + "'", balance: a.balance} }

func (a *Account) Sibling(owner string) *Account {
	if owner == "" {
		return nil
	}
	return NewAccount(owner, 0)
}

func (a *Account) Crash(i int) int64 { return a.history[i] }

func (a *Account) Slow(ms int) int64 {
	time.Sleep(time.Duration(ms) * time.Millisecond)
	return a.balance
}

func Total(a, b *Account) int64 { return a.balance + b.balance }

func Peek(a Account) int64 { return a.balance }

func Lookup(owner string) *Account {
	if owner == "nobody" {
		return nil
	}
	return NewAccount(owner, 1)
}

// Ledger has no constructor function but an unexported field: made by functions only.
type Ledger struct {
	entries []string
}

func (l *Ledger) Add(entry string) int {
	l.entries = append(l.entries, entry)
	return len(l.entries)
}

func EmptyLedger() *Ledger { return &Ledger{} }

func Fails() error { return errors.New("no") }
