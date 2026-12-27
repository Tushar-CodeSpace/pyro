# try / except / finally precedence: overriding return, re-raising, break/continue unwinding
def fin_overrides_return():
    try:
        return "try"
    finally:
        return "finally"

def fin_overrides_except_return():
    try:
        raise ValueError("boom")
    except ValueError:
        return "except"
    finally:
        return "finally"

def inner_fin_raises_caught_by_outer():
    try:
        try:
            return "inner_try"
        finally:
            raise ValueError("from_inner_fin")
    except ValueError as e:
        print("caught:", e)
    return "after"

def inner_fin_overrides_outer_return():
    try:
        return 1
    finally:
        try:
            return 2
        finally:
            print("inner_fin_ran")

def inner_fin_fallthrough_preserves_outer_return():
    try:
        return 42
    finally:
        try:
            pass
        finally:
            print("inner_pass_fin")

def reraise_through_finally():
    try:
        try:
            raise KeyError("missing")
        except KeyError:
            print("logging")
            raise
        finally:
            print("finally_on_reraise")
    except KeyError as e:
        print("outer_caught:", e)

print(fin_overrides_return())
print(fin_overrides_except_return())
print(inner_fin_raises_caught_by_outer())
print(inner_fin_overrides_outer_return())
print(inner_fin_fallthrough_preserves_outer_return())
reraise_through_finally()

# break / continue inside try/finally inside a loop
for i in range(4):
    try:
        if i == 1:
            print("cont", i)
            continue
        if i == 2:
            print("brk", i)
            break
        print("body", i)
    finally:
        print("loop_fin", i)

# Nested try/finally break runs inner then outer finally
for i in range(2):
    try:
        try:
            print("nested_brk")
            break
        finally:
            print("fin_inner")
    finally:
        print("fin_outer")
