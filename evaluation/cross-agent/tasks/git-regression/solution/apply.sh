git log --format=%H -S"qty >= have" -- inventory.py | tail -1 > REGRESSION.txt
sed -i '' 's/if qty >= have:/if qty > have:/' inventory.py
