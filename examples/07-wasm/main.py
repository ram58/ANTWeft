import fast

# The same program, run natively or as a Wasm component (`antweft run --wasm main.py`).
print(fast.add(40, 2), fast.count("wasm"))
