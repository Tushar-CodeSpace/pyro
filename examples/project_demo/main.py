from pkg import scale_and_bump

def main():
    nums: list[int] = [1, 2, 3, 4]
    total: int = 0
    for n in nums:
        total += scale_and_bump(n)
    print(total)

if __name__ == "__main__":
    main()
