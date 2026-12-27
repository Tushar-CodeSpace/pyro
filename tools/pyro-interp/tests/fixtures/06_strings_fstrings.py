# Strings, escapes, f-strings, and string methods
s = "  Hello, World!  "
print(s.strip())
print(s.strip().upper())
print(s.strip().lower())
print("xxhelloxx".strip("x"))
print("a,b,c".split(","))
print("one   two\tthree".split())
print(", ".join(["red", "green", "blue"]))
print("banana".replace("a", "o"))
print("banana".replace("a", "o", 2))
print("prefix_name".startswith("pre"), "prefix_name".startswith("post"))
print("file.py".endswith(".py"), "file.py".endswith(".rs"))
print("abcdef"[1:5:2], "abcdef"[::-1], "ab" * 3, 2 * "xy")
print("line1\nline2\ttab")
print(repr("hello"), repr("it's"), repr("both ' and \""))

# Adjacent literal concatenation
joined = "foo" "bar"
print(joined)

# F-strings
name = "pyro"
ver = 1
print(f"hello {name} v{ver}, calc={2 + 3 * 4}")
print(f"escaped {{braces}} and {name.upper()}")
