-- Database setup script for Polygon Arbitrage Bot
-- Run this manually to create the database

CREATE TABLE IF NOT EXISTS arbitrage_opportunities (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp DATETIME NOT NULL,
    token_pair TEXT NOT NULL,
    dex_buy TEXT NOT NULL,
    dex_sell TEXT NOT NULL,
    buy_price TEXT NOT NULL,
    sell_price TEXT NOT NULL,
    price_difference_percent TEXT NOT NULL,
    estimated_profit_usdc TEXT NOT NULL,
    trade_amount_usdc TEXT NOT NULL,
    gas_cost_usdc TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);

-- Indexes for better performance
CREATE INDEX IF NOT EXISTS idx_arbitrage_timestamp ON arbitrage_opportunities(timestamp);
CREATE INDEX IF NOT EXISTS idx_arbitrage_token_pair ON arbitrage_opportunities(token_pair);
CREATE INDEX IF NOT EXISTS idx_arbitrage_profit ON arbitrage_opportunities(estimated_profit_usdc);