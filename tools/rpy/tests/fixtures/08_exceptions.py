# try / except / finally / raise across call frames
def risky(n):
    if n == 0:
        raise ValueError("cannot be zero")
    if n < 0:
        raise RuntimeError("negative")
    return 100 // n

for n in [4, 0, -1]:
    try:
        res = risky(n)
        print("res", res)
    except ValueError as e:
        print("value:", e)
    except RuntimeError as e:
        print("runtime:", e)
    finally:
        print("done", n)

# Bare except
try:
    x = 1 // 0
except:
    print("bare caught")

# Return inside try/except runs finally
def with_return(mode):
    try:
        if mode == 1:
            return "from_try"
        raise KeyError("nope")
    except KeyError:
        return "from_except"
    finally:
        print("finally_mode", mode)

print(with_return(1))
print(with_return(2))

# Nested try and uncaught re-raise into outer handler
try:
    try:
        _ = [1, 2][9]
    except TypeError:
        print("wrong handler")
    finally:
        print("inner_fin")
except IndexError:
    print("outer_index")
