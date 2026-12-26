def square(n: int) -> int:
    return n * n

def main():
    total: int = 0
    for i in range(1, 5):
        total += square(i)
    print(f"hello from oxpy, sum_of_squares={total}")

if __name__ == "__main__":
    main()
