# Context managers: normal exit, suppression, propagation, nested, multi-item, return/break
class CM:
    def __init__(self, name, suppress=False):
        self.name = name
        self.suppress = suppress

    def __enter__(self):
        print("enter", self.name)
        return self.name + "_res"

    def __exit__(self, exc_type, exc_val, tb):
        print("exit", self.name, exc_type is not None, exc_val is not None, tb is None)
        return self.suppress

# Normal exit
with CM("normal") as val:
    print("body", val)

# Exception suppression
with CM("suppress", True) as val:
    print("before_err", val)
    raise ValueError("ignored")
print("after_suppressed")

# Exception propagation
try:
    with CM("propagate", False):
        raise KeyError("boom")
except KeyError as e:
    print("caught:", e)

# Multi-item with (LIFO exit order)
with CM("outer") as a, CM("inner") as b:
    print("multi:", a, b)

# Nested with where inner suppresses and outer sees no exception
with CM("top"):
    with CM("sub", True):
        raise RuntimeError("sub_err")
    print("top_continues")

# return inside with runs __exit__(None, None, None)
def with_return():
    with CM("ret"):
        print("returning")
        return 42

print("ret_val:", with_return())

# break / continue inside with inside a loop
for i in range(3):
    with CM("loop_" + str(i)):
        if i == 0:
            continue
        if i == 1:
            break
        print("unreachable")
print("loop_done")
