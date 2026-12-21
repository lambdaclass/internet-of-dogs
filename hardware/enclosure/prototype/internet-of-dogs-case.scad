// Internet of Dogs MVP Case for LILYGO T-SIM7080G-S3 + 18650
// Parametric OpenSCAD enclosure - elongated version matching board proportions
// Board: ~111 x 33 x 20 mm

// ==================== PARAMETERS ====================
board_length = 111;
board_width  = 33;
board_height = 20;

battery_diameter = 18.5;

wall = 2.2;
clearance = 1.0;

usb_width  = 10;
usb_height = 4.5;

// Outer dimensions (elongated)
case_length = board_length + wall*2 + clearance*2;   // ~117 mm
case_width  = board_width  + wall*2 + clearance*2;   // ~39 mm
case_height = board_height + battery_diameter + wall*2 + 3; // ~44 mm

// ==================== MODULES ====================

module rounded_box(l, w, h, r) {
    hull() {
        translate([r, r, 0]) cylinder(h=h, r=r);
        translate([l-r, r, 0]) cylinder(h=h, r=r);
        translate([r, w-r, 0]) cylinder(h=h, r=r);
        translate([l-r, w-r, 0]) cylinder(h=h, r=r);
    }
}

module case_bottom() {
    difference() {
        rounded_box(case_length, case_width, case_height/2 + 2, 3);
        
        translate([wall, wall, wall])
            rounded_box(case_length - wall*2, case_width - wall*2, case_height, 1.5);
        
        // USB-C on the short end
        translate([-1, (case_width-usb_width)/2, case_height/2 - usb_height/2])
            cube([wall+2, usb_width, usb_height]);
        
        // Collar strap slots (near both ends)
        translate([12, -1, 8])
            cube([10, case_width+2, 5]);
        translate([case_length-22, -1, 8])
            cube([10, case_width+2, 5]);
    }
}

module case_top() {
    translate([0, 0, case_height/2])
    difference() {
        rounded_box(case_length, case_width, case_height/2, 3);
        
        translate([wall, wall, -1])
            rounded_box(case_length - wall*2, case_width - wall*2, case_height/2, 1.5);
        
        // GPS antenna window (near one end)
        translate([case_length*0.72, (case_width-26)/2, -1])
            cube([26, 26, wall+2]);
    }
}

// ==================== VIEW ====================
// Uncomment the one you want to export

case_bottom();

// translate([0, case_width+15, 0]) case_top();

// Assembled visualization
// color([0.15,0.15,0.15]) case_bottom();
// color([0.25,0.25,0.25]) case_top();