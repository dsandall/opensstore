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
