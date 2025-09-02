# Polygon Arbitrage Bot 🚀

A high-performance arbitrage detection bot for the Polygon network that monitors price differences across multiple DEXes and identifies profitable trading opportunities.

## 🌟 Features

- **Multi-DEX Price Monitoring**: Simultaneously tracks prices across multiple decentralized exchanges
- **Real-time Arbitrage Detection**: Identifies profitable price differences between DEXes
- **SQLite Database Storage**: Persistent storage of arbitrage opportunities with indexing
- **Configurable Parameters**: Customizable trading amounts, profit thresholds, and monitoring intervals
- **Comprehensive Logging**: Detailed logging with visual console output
- **Gas Cost Estimation**: Factors in transaction costs for accurate profit calculations
- **Robust Error Handling**: Graceful handling of network issues and API failures

## 📋 Prerequisites

- **Rust** (1.70.0 or later)
- **Polygon RPC endpoint** (Alchemy, Infura, or public RPC)
- **SQLite** (automatically handled by the application)

## Example Output:
![alt text](image.png)