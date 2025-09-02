use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use ethers::prelude::*;
use log::{error, info, warn};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::time;

// Configuration structure
#[derive(Debug, Deserialize, Clone)]
pub struct Config {
    pub rpc_url: String,
    pub dexes: HashMap<String, DexConfig>,
    pub tokens: HashMap<String, TokenConfig>,
    pub trading: TradingConfig,
    pub database_url: String,
    pub check_interval_seconds: u64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct DexConfig {
    pub router_address: String,
    pub factory_address: String,
    pub name: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct TokenConfig {
    pub address: String,
    pub decimals: u8,
    pub symbol: String,
}

#[derive(Debug, Deserialize, Clone)]
pub struct TradingConfig {
    pub trade_amount_usdc: String, // Using string to handle large decimals
    pub min_profit_threshold_usdc: String,
    pub gas_cost_estimate_usdc: String,
}

// Data structures for arbitrage opportunities
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ArbitrageOpportunity {
    pub id: Option<i64>,
    pub timestamp: DateTime<Utc>,
    pub token_pair: String,
    pub dex_buy: String,
    pub dex_sell: String,
    pub buy_price: Decimal,
    pub sell_price: Decimal,
    pub price_difference_percent: Decimal,
    pub estimated_profit_usdc: Decimal,
    pub trade_amount_usdc: Decimal,
    pub gas_cost_usdc: Decimal,
}

#[derive(Debug, Clone)]
pub struct PriceInfo {
    pub price: Decimal,
    pub dex_name: String,
    pub timestamp: DateTime<Utc>,
}

// Uniswap V2 Router ABI (simplified)
abigen!(
    UniswapV2Router,
    r#"[
        function getAmountsOut(uint amountIn, address[] calldata path) external view returns (uint[] memory amounts)
        function getAmountsIn(uint amountOut, address[] calldata path) external view returns (uint[] memory amounts)
    ]"#
);

// Main Bot structure
pub struct ArbitrageBot {
    provider: Arc<Provider<Http>>,
    config: Config,
    db_pool: SqlitePool,
}

impl ArbitrageBot {
    pub async fn new(config: Config) -> Result<Self> {
        // Setup provider
        let provider = Provider::<Http>::try_from(&config.rpc_url)
            .context("Failed to connect to RPC")?;
        let provider = Arc::new(provider);

        // Setup database - create if it doesn't exist
        let db_pool = SqlitePool::connect(&config.database_url)
            .await
            .context("Failed to connect to database")?;

        // Create tables if they don't exist
        sqlx::query(
            r#"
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
            "#
        )
        .execute(&db_pool)
        .await
        .context("Failed to create database tables")?;

        // Create indexes
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_arbitrage_timestamp ON arbitrage_opportunities(timestamp);")
            .execute(&db_pool)
            .await?;
        
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_arbitrage_token_pair ON arbitrage_opportunities(token_pair);")
            .execute(&db_pool)
            .await?;

        sqlx::query("CREATE INDEX IF NOT EXISTS idx_arbitrage_profit ON arbitrage_opportunities(estimated_profit_usdc);")
            .execute(&db_pool)
            .await?;

        info!("Database setup completed successfully");

        Ok(Self {
            provider,
            config,
            db_pool,
        })
    }

    pub async fn run(&self) -> Result<()> {
        info!("Starting Polygon Arbitrage Bot main loop...");
        println!("🔄 Bot is now running - checking for opportunities every {} seconds", self.config.check_interval_seconds);
        
        let mut interval = time::interval(Duration::from_secs(self.config.check_interval_seconds));
        
        loop {
            interval.tick().await;
            
            println!("🔍 Checking for arbitrage opportunities... [{}]", Utc::now().format("%H:%M:%S"));
            
            if let Err(e) = self.check_arbitrage_opportunities().await {
                error!("Error checking arbitrage opportunities: {}", e);
                println!("❌ Error: {}", e);
            }
        }
    }

    async fn check_arbitrage_opportunities(&self) -> Result<()> {
        info!("Checking for arbitrage opportunities...");

        // For this example, we'll check WETH/USDC pair
        let weth_config = self.config.tokens.get("WETH")
            .context("WETH token config not found")?;
        let usdc_config = self.config.tokens.get("USDC")
            .context("USDC token config not found")?;

        let token_pair = format!("{}/{}", weth_config.symbol, usdc_config.symbol);
        println!("📊 Fetching {} prices from DEXes...", token_pair);
        
        // Get prices from different DEXes
        let mut prices = Vec::new();
        
        for (dex_name, dex_config) in &self.config.dexes {
            print!("   Querying {}... ", dex_name);
            match self.get_token_price(dex_config, weth_config, usdc_config).await {
                Ok(price) => {
                    println!("✅ ${:.2}", price);
                    info!("Price on {}: {} USDC per WETH", dex_name, price);
                    prices.push(PriceInfo {
                        price,
                        dex_name: dex_name.clone(),
                        timestamp: Utc::now(),
                    });
                }
                Err(e) => {
                    println!("❌ Failed: {}", e);
                    warn!("Failed to get price from {}: {}", dex_name, e);
                }
            }
        }

        // Check for arbitrage opportunities
        if prices.len() >= 2 {
            println!("🔄 Analyzing price differences...");
            self.detect_and_save_opportunities(&token_pair, &prices).await?;
        } else {
            println!("⚠️  Not enough price data to detect arbitrage opportunities");
            warn!("Not enough price data to detect arbitrage opportunities");
        }

        println!("✅ Check completed\n");
        Ok(())
    }

    async fn get_token_price(
        &self,
        dex_config: &DexConfig,
        token_in: &TokenConfig,
        token_out: &TokenConfig,
    ) -> Result<Decimal> {
        let router_address: Address = dex_config.router_address.parse()
            .context("Invalid router address")?;
        
        let router = UniswapV2Router::new(router_address, self.provider.clone());
        
        // Amount to check (1 WETH = 10^18 wei)
        let amount_in = U256::from(10).pow(U256::from(token_in.decimals));
        
        let path = vec![
            token_in.address.parse::<Address>()?,
            token_out.address.parse::<Address>()?,
        ];

        let amounts_out = router
            .get_amounts_out(amount_in, path)
            .call()
            .await
            .context("Failed to get amounts out from DEX")?;

        if amounts_out.len() < 2 {
            anyhow::bail!("Invalid response from DEX router");
        }

        let amount_out = amounts_out[1];
        
        // Convert to decimal considering token decimals
        let price = Decimal::from(amount_out.as_u128()) 
            / Decimal::from(10u128.pow(token_out.decimals as u32));

        Ok(price)
    }

    async fn detect_and_save_opportunities(
        &self,
        token_pair: &str,
        prices: &[PriceInfo],
    ) -> Result<()> {
        let min_profit_threshold: Decimal = self.config.trading.min_profit_threshold_usdc.parse()?;
        let trade_amount: Decimal = self.config.trading.trade_amount_usdc.parse()?;
        let gas_cost: Decimal = self.config.trading.gas_cost_estimate_usdc.parse()?;

        // Compare all pairs of prices
        for i in 0..prices.len() {
            for j in (i + 1)..prices.len() {
                let price1 = &prices[i];
                let price2 = &prices[j];

                let (buy_price, sell_price, dex_buy, dex_sell) = if price1.price < price2.price {
                    (price1.price, price2.price, &price1.dex_name, &price2.dex_name)
                } else {
                    (price2.price, price1.price, &price2.dex_name, &price1.dex_name)
                };

                let price_diff_percent = ((sell_price - buy_price) / buy_price) * Decimal::from(100);
                
                // Calculate potential profit
                let tokens_to_buy = trade_amount / buy_price;
                let revenue = tokens_to_buy * sell_price;
                let estimated_profit = revenue - trade_amount - gas_cost;

                if estimated_profit >= min_profit_threshold {
                    let opportunity = ArbitrageOpportunity {
                        id: None,
                        timestamp: Utc::now(),
                        token_pair: token_pair.to_string(),
                        dex_buy: dex_buy.clone(),
                        dex_sell: dex_sell.clone(),
                        buy_price,
                        sell_price,
                        price_difference_percent: price_diff_percent,
                        estimated_profit_usdc: estimated_profit,
                        trade_amount_usdc: trade_amount,
                        gas_cost_usdc: gas_cost,
                    };

                    // Big visual notification for opportunities
                    println!("\n🚨🚨🚨 ARBITRAGE OPPORTUNITY DETECTED! 🚨🚨🚨");
                    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━");
                    println!("💰 Pair: {}", token_pair);
                    println!("📈 Buy on {} at ${:.2}", dex_buy, buy_price);
                    println!("📉 Sell on {} at ${:.2}", dex_sell, sell_price);
                    println!("💵 Estimated Profit: ${:.2}", estimated_profit);
                    println!("📊 Price Difference: {:.2}%", price_diff_percent);
                    println!("━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━\n");

                    info!(
                        "🚀 ARBITRAGE OPPORTUNITY DETECTED! Buy {} on {} at ${:.2}, Sell on {} at ${:.2}, Estimated Profit: ${:.2}",
                        token_pair,
                        dex_buy,
                        buy_price,
                        dex_sell,
                        sell_price,
                        estimated_profit
                    );

                    self.save_opportunity(&opportunity).await?;
                } else {
                    println!("💡 Price difference found but profit too small: ${:.2} (threshold: ${:.2})", 
                           estimated_profit, min_profit_threshold);
                }
            }
        }

        Ok(())
    }

    async fn save_opportunity(&self, opportunity: &ArbitrageOpportunity) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO arbitrage_opportunities (
                timestamp, token_pair, dex_buy, dex_sell, buy_price, sell_price,
                price_difference_percent, estimated_profit_usdc, trade_amount_usdc, gas_cost_usdc
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#
        )
        .bind(&opportunity.timestamp)
        .bind(&opportunity.token_pair)
        .bind(&opportunity.dex_buy)
        .bind(&opportunity.dex_sell)
        .bind(opportunity.buy_price.to_string())
        .bind(opportunity.sell_price.to_string())
        .bind(opportunity.price_difference_percent.to_string())
        .bind(opportunity.estimated_profit_usdc.to_string())
        .bind(opportunity.trade_amount_usdc.to_string())
        .bind(opportunity.gas_cost_usdc.to_string())
        .execute(&self.db_pool)
        .await
        .context("Failed to save arbitrage opportunity")?;

        Ok(())
    }

    pub async fn get_recent_opportunities(&self, limit: i32) -> Result<Vec<ArbitrageOpportunity>> {
        let rows = sqlx::query(
            "SELECT id, timestamp, token_pair, dex_buy, dex_sell, buy_price, sell_price, price_difference_percent, estimated_profit_usdc, trade_amount_usdc, gas_cost_usdc FROM arbitrage_opportunities ORDER BY timestamp DESC LIMIT ?"
        )
        .bind(limit)
        .fetch_all(&self.db_pool)
        .await?;

        let mut opportunities = Vec::new();
        for row in rows {
            opportunities.push(ArbitrageOpportunity {
                id: Some(row.get("id")),
                timestamp: row.get("timestamp"),
                token_pair: row.get("token_pair"),
                dex_buy: row.get("dex_buy"),
                dex_sell: row.get("dex_sell"),
                buy_price: row.get::<String, _>("buy_price").parse()?,
                sell_price: row.get::<String, _>("sell_price").parse()?,
                price_difference_percent: row.get::<String, _>("price_difference_percent").parse()?,
                estimated_profit_usdc: row.get::<String, _>("estimated_profit_usdc").parse()?,
                trade_amount_usdc: row.get::<String, _>("trade_amount_usdc").parse()?,
                gas_cost_usdc: row.get::<String, _>("gas_cost_usdc").parse()?,
            });
        }

        Ok(opportunities)
    }
}

// Configuration loader
pub async fn load_config() -> Result<Config> {
    let config_str = tokio::fs::read_to_string("config.toml")
        .await
        .context("Failed to read config.toml")?;
    
    let config: Config = toml::from_str(&config_str)
        .context("Failed to parse config.toml")?;
    
    Ok(config)
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize logging with more visible output
    env_logger::Builder::from_default_env()
        .filter_level(log::LevelFilter::Info)
        .init();

    println!("🚀 Starting Polygon Arbitrage Bot...");
    info!("Logger initialized successfully");

    // Load configuration
    let config = match load_config().await {
        Ok(config) => {
            println!("✅ Configuration loaded successfully");
            config
        }
        Err(e) => {
            println!("❌ Failed to load configuration: {}", e);
            return Err(e);
        }
    };

    // Create and run the bot
    let bot = match ArbitrageBot::new(config).await {
        Ok(bot) => {
            println!("✅ Bot initialized successfully");
            bot
        }
        Err(e) => {
            println!("❌ Failed to initialize bot: {}", e);
            return Err(e);
        }
    };
    
    println!("🔍 Starting arbitrage detection loop...");
    println!("Press Ctrl+C to stop");
    
    // Start the main loop
    bot.run().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_price_calculation() {
        // Mock test for price calculation logic
        let buy_price = Decimal::from(2000);
        let sell_price = Decimal::from(2020);
        let trade_amount = Decimal::from(1000);
        let gas_cost = Decimal::from(5);

        let tokens_to_buy = trade_amount / buy_price;
        let revenue = tokens_to_buy * sell_price;
        let profit = revenue - trade_amount - gas_cost;

        assert!(profit > Decimal::from(0));
        println!("Calculated profit: {}", profit);
    }

    #[test]
    fn test_config_parsing() {
        let config_toml = r#"
        rpc_url = "https://polygon-rpc.com"
        database_url = "sqlite:arbitrage.db"
        check_interval_seconds = 30

        [trading]
        trade_amount_usdc = "1000.0"
        min_profit_threshold_usdc = "5.0"
        gas_cost_estimate_usdc = "2.0"

        [tokens.WETH]
        address = "0x7ceB23fD6bC0adD59E62ac25578270cFf1b9f619"
        decimals = 18
        symbol = "WETH"

        [tokens.USDC]
        address = "0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174"
        decimals = 6
        symbol = "USDC"

        [dexes.uniswap]
        router_address = "0xa5E0829CaCEd8fFDD4De3c43696c57F7D7A678ff"
        factory_address = "0x5757371414417b8C6CAad45bAeF941aBc7d3Ab32"
        name = "Uniswap"

        [dexes.quickswap]
        router_address = "0xa5E0829CaCEd8fFDD4De3c43696c57F7D7A678ff"
        factory_address = "0x5757371414417b8C6CAad45bAeF941aBc7d3Ab32"
        name = "QuickSwap"
        "#;

        let config: Config = toml::from_str(config_toml).unwrap();
        assert_eq!(config.rpc_url, "https://polygon-rpc.com");
        assert!(config.dexes.contains_key("uniswap"));
    }
}