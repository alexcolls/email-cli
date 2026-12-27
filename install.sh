#!/bin/bash
# Email CLI Installation Script
# Builds the email command from source and installs it

set -eo pipefail  # Exit on error, also inside pipes

# ============================================================================
# Color definitions for output formatting
# ============================================================================
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
CYAN='\033[0;36m'
MAGENTA='\033[0;35m'
BOLD='\033[1m'
RESET='\033[0m'

# ============================================================================
# Global variables
# ============================================================================
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OS_TYPE=""
SHELL_TYPE=""
SHELL_CONFIG=""
BIN_DIR="$HOME/.local/bin"
INSTALL_PATH="$BIN_DIR/email"
MIN_RUST="1.98"
LOG_FILE="/tmp/email-cli_install.log"

# ============================================================================
# Utility Functions
# ============================================================================

print_header() {
    echo -e "${CYAN}${BOLD}"
    echo "╔════════════════════════════════════════════════════════════════════╗"
    echo "║                    Email CLI Installation Script                  ║"
    echo "║                     Decentralized Email                            ║"
    echo "╚════════════════════════════════════════════════════════════════════╝"
    echo -e "${RESET}"
}

print_status() {
    local status=$1
    local message=$2
    
    case $status in
        "success")
            echo -e "${GREEN}✓${RESET} $message"
            ;;
        "error")
            echo -e "${RED}✗${RESET} $message"
            ;;
        "info")
            echo -e "${BLUE}ℹ${RESET} $message"
            ;;
        "warning")
            echo -e "${YELLOW}⚠${RESET} $message"
            ;;
        "progress")
            echo -e "${CYAN}→${RESET} $message"
            ;;
    esac
}

log_message() {
    echo "[$(date '+%Y-%m-%d %H:%M:%S')] $1" >> "$LOG_FILE"
}

handle_error() {
    local message=$1
    print_status "error" "$message"
    log_message "ERROR: $message"
    echo -e "\n${YELLOW}Check log file for details: $LOG_FILE${RESET}"
    exit 1
}

# ============================================================================
# Detection Functions
# ============================================================================

detect_os() {
    print_status "progress" "Detecting operating system..."
    
    case "$(uname -s)" in
        Linux*)
            OS_TYPE="Linux"
            print_status "success" "Detected: Linux"
            ;;
        Darwin*)
            OS_TYPE="macOS"
            print_status "success" "Detected: macOS"
            ;;
        *)
            handle_error "Unsupported operating system: $(uname -s)"
            ;;
    esac
    
    log_message "Detected OS: $OS_TYPE"
}

detect_shell() {
    print_status "progress" "Detecting shell environment..."
    
    if [ -n "$ZSH_VERSION" ]; then
        SHELL_TYPE="zsh"
    elif [ -n "$BASH_VERSION" ]; then
        SHELL_TYPE="bash"
    else
        case "$SHELL" in
            */zsh)
                SHELL_TYPE="zsh"
                ;;
            */bash)
                SHELL_TYPE="bash"
                ;;
            *)
                SHELL_TYPE="bash"
                ;;
        esac
    fi
    
    print_status "success" "Detected shell: $SHELL_TYPE"
    log_message "Detected shell: $SHELL_TYPE"
}

detect_shell_config() {
    print_status "progress" "Locating shell configuration file..."
    
    if [ "$SHELL_TYPE" = "zsh" ]; then
        if [ -f "$HOME/.zshrc" ]; then
            SHELL_CONFIG="$HOME/.zshrc"
        else
            SHELL_CONFIG="$HOME/.zshrc"
        fi
    else
        if [ -f "$HOME/.bashrc" ]; then
            SHELL_CONFIG="$HOME/.bashrc"
        elif [ -f "$HOME/.bash_profile" ]; then
            SHELL_CONFIG="$HOME/.bash_profile"
        else
            SHELL_CONFIG="$HOME/.bashrc"
        fi
    fi
    
    print_status "success" "Shell config: $SHELL_CONFIG"
    log_message "Shell config file: $SHELL_CONFIG"
}

# ============================================================================
# Dependency Checking Functions
# ============================================================================

check_command() {
    command -v "$1" >/dev/null 2>&1
}

check_dependencies() {
    print_status "progress" "Checking required dependencies..."
    
    # rustup is the user's choice to run, so only explain how to get it
    if ! check_command cargo; then
        handle_error "Rust is not installed. Get it from https://rustup.rs and run this again."
    fi
    
    local rust_version
    rust_version="$(rustc --version | cut -d' ' -f2)"
    if [ "$(printf '%s\n' "$MIN_RUST" "$rust_version" | sort -V | head -1)" != "$MIN_RUST" ]; then
        handle_error "Rust $MIN_RUST or newer is needed, found $rust_version. Update it with: rustup update"
    fi
    print_status "success" "Found Rust $rust_version"
    
    # The encryption libraries contain some C code
    if ! check_command cc; then
        print_status "info" "Installing a C compiler..."
        install_dependencies gcc
    fi
    print_status "success" "Found a C compiler"
    
    if ! check_command tor; then
        print_status "info" "Optional: install tor to use \"email serve\" and to hide your IP address"
    fi
}

install_dependencies() {
    local deps=("$@")
    
    if [ "$OS_TYPE" = "Linux" ]; then
        if check_command apt-get; then
            sudo apt-get update && sudo apt-get install -y "${deps[@]}"
        elif check_command dnf; then
            sudo dnf install -y "${deps[@]}"
        elif check_command pacman; then
            sudo pacman -S --noconfirm "${deps[@]}"
        else
            handle_error "Could not detect package manager. Please install ${deps[*]} manually."
        fi
    else
        if check_command brew; then
            brew install "${deps[@]}"
        else
            handle_error "Homebrew not found. Please install ${deps[*]} manually."
        fi
    fi
    
    print_status "success" "Dependencies installed successfully"
}

# ============================================================================
# Installation Functions
# ============================================================================

install_email_cli() {
    echo ""
    echo -e "${BOLD}${BLUE}═══════════════════════════════════════════════════════════════${RESET}"
    echo -e "${BOLD}${BLUE}  Installing Email CLI${RESET}"
    echo -e "${BOLD}${BLUE}═══════════════════════════════════════════════════════════════${RESET}"
    echo ""
    
    print_status "progress" "Building. The first time takes a few minutes..."
    if ! cargo build --release --locked \
        --manifest-path "$SCRIPT_DIR/Cargo.toml" --target-dir "$SCRIPT_DIR/target" 2>&1 | tee -a "$LOG_FILE"; then
        handle_error "The build failed"
    fi
    print_status "success" "Built the email command"
    
    # Create bin directory
    mkdir -p "$BIN_DIR"
    
    if [ -L "$INSTALL_PATH" ] || [ -f "$INSTALL_PATH" ]; then
        print_status "warning" "Existing email command found, replacing it..."
        rm -f "$INSTALL_PATH"
    fi
    
    install -m 755 "$SCRIPT_DIR/target/release/email" "$INSTALL_PATH"
    print_status "success" "Installed: $INSTALL_PATH"
    log_message "Installed: $INSTALL_PATH"
    
    # Add to PATH if needed
    add_to_path
    
    # Verify installation
    print_status "progress" "Verifying installation..."
    if "$INSTALL_PATH" --version >/dev/null 2>&1; then
        print_status "success" "Installation verified"
        log_message "Installation verified successfully"
    else
        print_status "warning" "Could not verify installation completely"
    fi
    
    # Success message
    echo ""
    echo -e "${GREEN}${BOLD}✓ Email CLI Installation Complete!${RESET}"
    echo ""
    echo -e "${BOLD}Installation details:${RESET}"
    echo -e "  • Command: ${CYAN}$INSTALL_PATH${RESET}"
    echo -e "  • Your keys and mail: ${CYAN}$HOME/.config/email-cli${RESET}"
    echo ""
    echo -e "${BOLD}Next steps:${RESET}"
    
    if ! echo "$PATH" | grep -q "$BIN_DIR"; then
        echo -e "  1. ${YELLOW}Restart your terminal${RESET} or run: ${CYAN}source $SHELL_CONFIG${RESET}"
        echo -e "  2. Run the application: ${YELLOW}email help${RESET}"
    else
        echo -e "  • Run the application: ${YELLOW}email help${RESET}"
    fi
    
    echo ""
    echo -e "${BOLD}Usage examples:${RESET}"
    echo -e "  ${YELLOW}email create${RESET}        # Create an address"
    echo -e "  ${YELLOW}email send${RESET}          # Write a message"
    echo -e "  ${YELLOW}email inbox${RESET}         # Check for mail"
    echo -e "  ${YELLOW}email export${RESET}        # Back up your private key"
    echo ""
    
    log_message "Installation completed successfully"
}

add_to_path() {
    print_status "progress" "Checking PATH configuration..."
    
    # Check if $BIN_DIR is already in PATH
    if echo "$PATH" | grep -q "$BIN_DIR"; then
        print_status "success" "$BIN_DIR is already in PATH"
        log_message "$BIN_DIR already in PATH"
        return 0
    fi
    
    # Check if it's already in the shell config
    if [ -f "$SHELL_CONFIG" ] && grep -q "$BIN_DIR" "$SHELL_CONFIG"; then
        print_status "success" "$BIN_DIR is configured in $SHELL_CONFIG"
        log_message "$BIN_DIR already configured in shell config"
        return 0
    fi
    
    # Add to shell config
    print_status "progress" "Adding $BIN_DIR to PATH in $SHELL_CONFIG..."
    
    # Backup shell config
    if [ -f "$SHELL_CONFIG" ]; then
        cp "$SHELL_CONFIG" "${SHELL_CONFIG}.backup.$(date +%Y%m%d_%H%M%S)"
        print_status "info" "Backed up shell config"
    fi
    
    # Add to config file
    {
        echo ""
        echo "# Added by Email CLI installer on $(date)"
        echo 'export PATH="$HOME/.local/bin:$PATH"'
    } >> "$SHELL_CONFIG"
    
    print_status "success" "Added to PATH in $SHELL_CONFIG"
    log_message "Added $BIN_DIR to PATH in $SHELL_CONFIG"
    
    # Update current session
    export PATH="$BIN_DIR:$PATH"
}

# ============================================================================
# Main Installation Flow
# ============================================================================

main() {
    # Initialize log file
    echo "Email CLI Installation Log - $(date)" > "$LOG_FILE"
    log_message "Installation started"
    
    # Print header
    clear
    print_header
    
    # Detect environment
    detect_os
    detect_shell
    detect_shell_config
    
    echo ""
    print_status "info" "Environment detected: $OS_TYPE with $SHELL_TYPE"
    echo ""
    
    # Check dependencies
    echo -e "${BOLD}Checking dependencies...${RESET}"
    echo ""
    check_dependencies
    
    echo ""
    print_status "success" "All dependencies are satisfied"
    echo ""
    
    # Install
    install_email_cli
    
    echo -e "${GREEN}${BOLD}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${RESET}"
    echo -e "${GREEN}${BOLD}  Installation log saved to: $LOG_FILE${RESET}"
    echo -e "${GREEN}${BOLD}━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━${RESET}"
    echo ""
    
    log_message "Installation completed successfully"
}

# ============================================================================
# Script Entry Point
# ============================================================================

# Parse command line arguments
while [[ $# -gt 0 ]]; do
    case $1 in
        --help|-h)
            print_header
            echo "Usage: $0 [OPTIONS]"
            echo ""
            echo "Options:"
            echo "  --help, -h     Show this help message"
            echo ""
            echo "This script builds Email CLI and installs it to ~/.local/bin."
            echo "Requirements: Rust 1.98 or newer, a C compiler"
            echo ""
            exit 0
            ;;
        *)
            echo "Unknown option: $1"
            echo "Use --help for usage information"
            exit 1
            ;;
    esac
done

# Run main installation
main
