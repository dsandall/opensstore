# Clock pin
set_property PACKAGE_PIN W5 [get_ports {clk}]
set_property IOSTANDARD LVCMOS33 [get_ports {clk}]

# LEDs
set_property PACKAGE_PIN U16 [get_ports {led[0]}]
set_property PACKAGE_PIN E19 [get_ports {led[1]}]
set_property PACKAGE_PIN U19 [get_ports {led[2]}]
set_property PACKAGE_PIN V19 [get_ports {led[3]}]
set_property IOSTANDARD LVCMOS33 [get_ports {led[0]}]
set_property IOSTANDARD LVCMOS33 [get_ports {led[1]}]
set_property IOSTANDARD LVCMOS33 [get_ports {led[2]}]
set_property IOSTANDARD LVCMOS33 [get_ports {led[3]}]

# Pmod JC pins 1-4
set_property PACKAGE_PIN K17 [get_ports {jc[0]}]
set_property PACKAGE_PIN M18 [get_ports {jc[1]}]
set_property PACKAGE_PIN N17 [get_ports {jc[2]}]
set_property PACKAGE_PIN P18 [get_ports {jc[3]}]
set_property IOSTANDARD LVCMOS33 [get_ports {jc[0]}]
set_property IOSTANDARD LVCMOS33 [get_ports {jc[1]}]
set_property IOSTANDARD LVCMOS33 [get_ports {jc[2]}]
set_property IOSTANDARD LVCMOS33 [get_ports {jc[3]}]

# Pmod JC pin 7 — active-high reset
set_property PACKAGE_PIN L17 [get_ports {rst}]
set_property IOSTANDARD LVCMOS33 [get_ports {rst}]

create_clock -period 10.0 [get_ports {clk}]

# The Otter cores run on sclk = bufg/2 (two_otter_top.v: `always @(posedge bufg)
# sclk <= ~sclk`), NOT on the 10 ns input clk. Without this generated clock, Vivado
# leaves the whole sclk datapath with "no clock" and reports fmax for the tiny clk
# domain (the divider FF) only — an unsound ~500 MHz. Define sclk so STA times the
# real core datapath (~20 ns period).
create_generated_clock -name sclk -source [get_pins sclk_reg/C] -divide_by 2 [get_pins sclk_reg/Q]

# USB-UART TX (A18) -> FT2232 ch B -> /dev/ttyUSB1 (per-core status)
set_property PACKAGE_PIN A18 [get_ports {RsTx}]
set_property IOSTANDARD LVCMOS33 [get_ports {RsTx}]
